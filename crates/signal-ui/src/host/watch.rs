//! The project folder's watch: live reloads of the running project's files,
//! the stopped project's graph push, and the pattern files.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_project::PATTERNS;
use signal_project::live::{ProjectWatcher, ReloadError, WATCH_INTERVAL_MS, reload_with_bases};

use crate::panel::Panel;
use crate::panel_write::sha256_hex;

use super::run::{Observed, take_muted};
use super::{Host, lines};

/// The longest wait between two tries of a reload that keeps failing.
const RETRY_MOST: Duration = Duration::from_secs(5);

/// A failed reload to be tried again (`Host::watch`).
pub(super) struct Retry {
    failed: Instant,
    wait: Duration,
    why: String,
}

impl Retry {
    /// `why` failed at `now`, after `before` (the last failure, if the files
    /// have not changed since): the wait doubles while the reason stays.
    fn after(before: Option<Retry>, why: String, now: Instant) -> Retry {
        let wait = match before {
            Some(before) if before.why == why => (before.wait * 2).min(RETRY_MOST),
            _ => Duration::from_millis(WATCH_INTERVAL_MS),
        };
        Retry {
            failed: now,
            wait,
            why,
        }
    }

    fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.failed) >= self.wait
    }
}

impl Host {
    /// Every 100 ms: a changed project folder is applied live.
    pub(super) fn watch(&mut self) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if run.watched.elapsed() < Duration::from_millis(WATCH_INTERVAL_MS) {
            return;
        }
        run.watched = Instant::now();
        let changed = match run.watcher.as_mut().map(ProjectWatcher::changes) {
            Some(Ok(changed)) => changed,
            Some(Err(error)) => {
                self.messages.push(format!("watch: {error}"));
                Vec::new()
            }
            None => Vec::new(),
        };
        if changed.is_empty() && !run.retry.as_ref().is_some_and(|r| r.due(Instant::now())) {
            return;
        }
        let files: Vec<String> = changed
            .iter()
            .map(|f| f.to_string_lossy().into_owned())
            .collect();
        // Presentation only (`ui/…`, but a sample's WAV there): no load
        // reads it, so nothing is reloaded or planned; the clients are
        // told, and `graph` (the schematic's positions) is pushed.
        if run.retry.is_none()
            && run
                .watcher
                .as_ref()
                .is_some_and(|w| w.presentation_only(&changed))
        {
            let message = format!(
                "presentation files changed ({}): nothing to apply",
                files.join(", ")
            );
            self.messages.push(format!("watch: {message}"));
            if let Some(mode) = self.app.as_mut() {
                mode.reload = Some((message.clone(), false));
            }
            self.broadcast(&json!({
                "type": "reload",
                "sets": 0,
                "swap": null,
                "removed": 0,
                "replaced": 0,
                "loadSwap": null,
                "message": message,
                "files": files,
                "presentation": true,
            }));
            self.push_graph(false);
            return;
        }
        let failed = run.retry.take();
        self.reloads += 1;
        // Read before the reload: a later edit makes it differ from the file.
        let file = signal_project::read_regular_to_string(
            self.opening.dir.join(signal_project::PROJECT_FILE),
        )
        .ok();
        run.file = None;
        // ADR 0045 phase 2: the project before, to report the auto ports
        // the reload retypes (kept only when it holds a slot).
        let before = run
            .current
            .files
            .iter()
            .any(|f| f.text.contains("slot"))
            .then(|| run.current.clone());
        // ADR 0044 §8: the live bases the added voices of a poly slot take.
        let bases: std::collections::BTreeMap<signal_core::PortAddress, f64> = self
            .live
            .values
            .iter()
            .map(|(port, value)| (port.clone(), value.base))
            .collect();
        let mut observed = Observed {
            values: &mut self.live.values,
            reports: &mut self.reports,
            muted: &mut self.muted,
            sleeps: &mut self.sleeps,
        };
        let result = reload_with_bases(
            &mut run.controller,
            &mut run.live,
            &mut observed,
            &mut run.current,
            &self.opening.dir,
            &self.registry,
            &|port| bases.get(port).copied(),
        );
        // This run's, taken now: a later run must never show them.
        take_muted(&mut self.muted, run, self.plan.as_ref(), &mut self.messages);
        let mut reloaded = None;
        // A swap's `graph` is pushed once it commits (`poll`).
        let swapping = matches!(&result, Ok(applied) if applied.swap.is_some());
        let notice = match result {
            Ok(applied) => {
                run.file = file;
                reloaded = Some((
                    Panel::new(&run.current, &self.registry),
                    run.current.plan(&self.registry).ok().map(|p| p.plan),
                ));
                self.messages.push(format!("watch: {applied}"));
                let edited = applied.sets > 0 || applied.swap.is_some();
                let retyped = before.as_ref().map_or_else(Vec::new, |before| {
                    signal_project::retyped_by(before, &run.current, &self.registry)
                });
                (
                    json!({
                        "type": "reload",
                        "sets": applied.sets,
                        "swap": applied.swap,
                        "removed": applied.removed,
                        "replaced": applied.replaced,
                        "loadSwap": applied.load_swap,
                        "message": applied.to_string(),
                        "files": files,
                        "presentation": false,
                        "retyped": retyped,
                    }),
                    edited && applied.swap.is_none(),
                )
            }
            Err(ReloadError::Invalid(diagnostics)) => {
                let message = format!("{}; keeping the last good version", lines(&diagnostics));
                self.messages.push(format!("watch: {message}"));
                (json!({"type": "reload.error", "message": message}), false)
            }
            Err(ReloadError::Failed(message)) => {
                // Said once per reason and change of the files, not per try.
                let again = changed.is_empty()
                    && failed.as_ref().is_some_and(|failed| failed.why == message);
                run.retry = Some(Retry::after(failed, message.clone(), Instant::now()));
                if again {
                    return;
                }
                let message = format!("{message}; keeping the last good version, retrying");
                self.messages.push(format!("watch: {message}"));
                (json!({"type": "reload.error", "message": message}), false)
            }
        };
        if let Some((panel, plan)) = reloaded {
            // The running project changed (a swap is a new version too).
            self.graph_playing = None;
            // The reload sent every port what differs from the file: a
            // control written while its live send was refused now holds it.
            for (instance, parameter) in std::mem::take(&mut self.live.resend) {
                self.panel.release(&instance, &parameter);
            }
            self.reconcile(panel);
            self.replace_plan(plan);
            self.reshape_vectors(true);
        }
        if let Some(mode) = self.app.as_mut() {
            let error = notice.0.get("type") == Some(&json!("reload.error"));
            let message = notice.0.get("message").and_then(Value::as_str);
            mode.reload = message.map(|m| (m.to_owned(), error));
        }
        self.take_reports();
        self.broadcast(&notice.0);
        // A swap is described once it commits (`poll`); new bases now.
        if notice.1 {
            let describe = self.describe(false);
            self.broadcast(&describe);
        }
        // `ui/schematic.toml` changes come this way too.
        if !swapping {
            self.push_graph(false);
        }
        self.push_patterns(&changed);
    }

    /// Every pattern file among `changed` (`patterns/<name>.toml`, the
    /// project's own) pushed as `pattern.written` with its text and base
    /// (`origin: "file"`): a pattern changed on disk (an editor, another
    /// program, an agent writing files) reaches the open pattern editors
    /// at once, as another client's `pattern.write` does (external review,
    /// C). A removed file, or one reached through a link, is not pushed.
    fn push_patterns(&mut self, changed: &[PathBuf]) {
        for file in changed {
            let in_patterns = file.parent() == Some(Path::new(PATTERNS))
                && file.extension().is_some_and(|e| e == "toml");
            let Some(name) = file
                .file_stem()
                .and_then(|n| n.to_str())
                .filter(|_| in_patterns)
            else {
                continue;
            };
            let message = json!({"name": name});
            let Ok((name, path, linked)) = self.pattern_path(&message) else {
                continue;
            };
            if linked {
                continue;
            }
            let Ok(text) = signal_project::read_regular_to_string(&path) else {
                continue;
            };
            self.broadcast(&json!({
                "type": "pattern.written",
                "name": name,
                "base": sha256_hex(text.as_bytes()),
                "text": text,
                "origin": "file",
            }));
        }
    }

    /// App mode, stopped: every 100 ms a changed folder pushes `graph` (its
    /// structure or its positions). Not while switched off: switching on
    /// pushes what changed meanwhile (`handle`).
    pub(super) fn watch_stopped(&mut self) {
        let opened = self.app.as_ref().is_some_and(|m| m.opened);
        if self.run.is_some() || !opened {
            self.idle_watch = None;
            return;
        }
        if !self.powered() {
            return;
        }
        let Some((watcher, polled)) = self.idle_watch.as_mut() else {
            self.idle_watch = ProjectWatcher::new(&self.opening.dir)
                .ok()
                .map(|w| (w, Instant::now()));
            return;
        };
        if polled.elapsed() < Duration::from_millis(WATCH_INTERVAL_MS) {
            return;
        }
        *polled = Instant::now();
        let changed = watcher.changes().unwrap_or_default();
        if !changed.is_empty() {
            // Waiting for the device: the project's files changed (its
            // `sample_rate`, say), so it is tried again.
            if let Some(wait) = self.app.as_mut().and_then(|m| m.device_wait.as_mut()) {
                wait.once = true;
            }
            self.push_graph(false);
            self.push_patterns(&changed);
        }
    }

    /// Takes `file` as it is now as seen by the watches.
    pub(super) fn seen(&mut self, file: &Path) {
        let run = self.run.as_mut().and_then(|r| r.watcher.as_mut());
        let idle = self.idle_watch.as_mut().map(|(w, _)| w);
        for watcher in run.into_iter().chain(idle) {
            let stamp = watcher.stamp(file);
            watcher.accept(file, stamp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_that_keeps_failing_is_tried_ever_more_rarely() {
        let now = Instant::now();
        let mut retry = Retry::after(None, "gone".to_owned(), now);
        assert!(!retry.due(now) && retry.due(now + Duration::from_millis(WATCH_INTERVAL_MS)));
        for _ in 0..10 {
            retry = Retry::after(Some(retry), "gone".to_owned(), now);
        }
        assert_eq!(retry.wait, RETRY_MOST);
        // Another reason starts over.
        let other = Retry::after(Some(retry), "full".to_owned(), now);
        assert_eq!(other.wait, Duration::from_millis(WATCH_INTERVAL_MS));
    }
}
