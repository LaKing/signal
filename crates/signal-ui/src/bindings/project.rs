//! A project's panels and plane checked together.

use std::path::Path;

use signal_core::{Direction, PortShape, Registry, SinkKind};
use signal_graph::ExecutionPlan;
use signal_project::{Diagnostic, Project, Severity};

use super::check::{check, check_scoped};
use super::targets::{Scope, Targets};
use super::{Checked, Finding, MAIN_PANEL, panel_files};
use crate::panel::Panel;

/// Checks every panel of the project in `dir` (loaded as `project`) against
/// its plan: `signal ui check`.
pub fn check_project(
    dir: &Path,
    project: &Project,
    registry: &Registry,
) -> Result<Vec<Checked>, String> {
    let plan = project
        .plan(registry)
        .map_err(|_| "the project does not plan".to_owned())?
        .plan;
    let panel = Panel::new(project, registry);
    let targets = Targets {
        plan: &plan,
        panel: &panel,
    };
    let ui = crate::project_ui(dir);
    let mut checked = Vec::new();
    for path in panel_files(&ui).map_err(|e| format!("{}: {e}", ui.display()))? {
        let text = signal_project::read_regular_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        checked.push(check(&format!("ui/{name}"), &text, &targets));
    }
    // ADR 0046: the slots' parts, each at its roots.
    let parts = ui.join(crate::parts::PARTS_DIR);
    for path in panel_files(&parts).map_err(|e| format!("{}: {e}", parts.display()))? {
        let text = signal_project::read_regular_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        checked.push(check_file(
            &format!("{}/{name}", crate::parts::PARTS_DIR),
            &text,
            &targets,
        ));
    }
    // ADR 0046 §9: the project templates' parts, at each slot from them.
    let templates = ui.join(crate::parts::TEMPLATES_DIR);
    for path in panel_files(&templates).map_err(|e| format!("{}: {e}", templates.display()))? {
        let text = signal_project::read_regular_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        checked.push(check_file(
            &format!("{}/{name}", crate::parts::TEMPLATES_DIR),
            &text,
            &targets,
        ));
    }
    // ADR 0035 §10: each top-level include's panel, rooted at it.
    for key in top_includes(dir) {
        let Some(folder) = crate::http::include_ui(dir, &key) else {
            continue;
        };
        if let Ok(text) = signal_project::read_regular_to_string(folder.join(MAIN_PANEL)) {
            // Named as the host reaches it (`../studio/ui/main.html`); a `.signal` include's as `panel.read` names it.
            let file = folder.strip_prefix(dir).map_or_else(
                |_| format!("include/{key}/{MAIN_PANEL}"),
                |ui| format!("{}/{MAIN_PANEL}", ui.display()),
            );
            checked.push(check_include(&file, &key, &text, &targets));
        }
    }
    // ADR 0051 §4: the plane's Stacks, against the panel's cards and the top-level slots with a part.
    if let Some(plane) = check_plane(&ui, &panel, &plan) {
        checked.push(plane);
    }
    Ok(checked)
}

/// `ui/plane.toml` checked (ADR 0051 §4), when the project has one: its
/// entries against the cards of `ui/main.html` (without one, the generated
/// panel's: a card per instance with parameters, one per top-level slot,
/// and `output` when an audio sink has signal inputs) and the top-level slots with a part.
/// The top-level instances of the project in `dir` that include a project
/// (`project = …`; not a slot's load), in file order.
fn top_includes(dir: &Path) -> Vec<String> {
    let Ok(text) = signal_project::read_regular_to_string(dir.join(signal_project::PROJECT_FILE))
    else {
        return Vec::new();
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    table
        .get("instances")
        .and_then(toml::Value::as_table)
        .map(|instances| {
            instances
                .iter()
                .filter(|(_, entry)| entry.get("project").is_some())
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn check_plane(ui: &Path, panel: &Panel, plan: &ExecutionPlan) -> Option<Checked> {
    let path = ui.join(crate::plane::PLANE_FILE);
    let text = signal_project::read_regular_to_string(&path).ok()?;
    let main = ui.join(MAIN_PANEL);
    let card = |id: String, slot: Option<&str>| crate::plane::Card {
        id,
        heading: String::new(),
        slot: slot.map(str::to_owned),
    };
    let cards: Vec<crate::plane::Card> = match signal_project::read_regular_to_string(&main) {
        Ok(html) => crate::plane::panel_cards(&html),
        Err(_) => {
            let mut ids: Vec<crate::plane::Card> = panel
                .view(&std::collections::BTreeMap::new())
                .into_iter()
                .filter(|i| !panel.is_slot(&i.name) && !i.name.contains('/'))
                .map(|i| card(crate::plane::card_slug(&i.name), None))
                .collect();
            // The generated panel's slot cards show their slots.
            ids.extend(
                panel
                    .part_keys()
                    .filter(|k| panel.is_slot(k))
                    .map(|k| card(crate::plane::card_slug(k), Some(k))),
            );
            // The output card, as the page generates it: only for an audio sink with signal inputs.
            let sink = plan.instances.iter().any(|i| {
                i.descriptor.sink == Some(SinkKind::Audio)
                    && i.descriptor
                        .ports
                        .iter()
                        .any(|p| p.direction == Direction::In && p.shape == PortShape::Signal)
            });
            if sink {
                ids.push(card("output".to_owned(), None));
            }
            ids
        }
    };
    let mut slots: Vec<String> = panel
        .part_keys()
        .filter(|k| {
            !k.contains('.')
                && ui
                    .join(crate::parts::PARTS_DIR)
                    .join(format!("{k}.html"))
                    .is_file()
        })
        .map(str::to_owned)
        .collect();
    // ADR 0035 §10: a top-level include is an instrument named by its key.
    slots.extend(top_includes(ui.parent().unwrap_or(ui)));
    let file = format!("ui/{}", crate::plane::PLANE_FILE);
    let findings = crate::plane::check(&file, &text, &cards, &slots);
    Some(Checked {
        file,
        controls: 0,
        bindings: 0,
        findings,
    })
}

/// ADR 0035 §10: the panel of the project the top-level instance `key`
/// includes, named `file` (`../studio/ui/main.html`, or `panel.read`'s
/// `include/<key>/main.html`), checked in the host: each bind rooted at
/// `/<key>` must be a control of the host (an override in the entry's
/// `set`), so one a parameter an export reaches is reported (the export's
/// control is the entry's, `/<key>.<name>`); its patterns are its own.
pub fn check_include(file: &str, key: &str, text: &str, targets: &Targets<'_>) -> Checked {
    let root = format!("/{key}");
    check_scoped(file, text, targets, Scope::Include { key, root: &root })
}

/// The panel file `name` of the project's `ui/` (`main.html`,
/// `parts/synth.html`) checked as its place says (ADR 0046): a host panel's
/// binds as written; a slot's part at each of its roots (one per instance
/// of a composite whose slot it is), its findings merged.
pub fn check_file(name: &str, text: &str, targets: &Targets<'_>) -> Checked {
    let file = format!("ui/{name}");
    if name.starts_with("interfaces/") {
        return check_template(&file, name, text, targets);
    }
    if !name.starts_with("parts/") {
        return check(&file, text, targets);
    }
    let whole = |message: String| Checked {
        file: file.clone(),
        controls: 0,
        bindings: 0,
        findings: vec![Finding {
            control: None,
            diagnostic: Diagnostic::at(Severity::Error, &file, text, 0, message),
        }],
    };
    let Some(key) = crate::parts::key_of(name) else {
        return whole(format!(
            "{file} is no part's name: a slot's part is ui/parts/<slot>.html or ui/parts/<composite>.<slot>.html"
        ));
    };
    let Some(roots) = targets.panel.part_roots(key) else {
        return whole(format!(
            "{file} is the part of `{}`, which is no slot of the project: rename or remove the file (ADR 0046)",
            crate::parts::marker(key)
        ));
    };
    if roots.is_empty() {
        // A composite's slot with no instance: only what the text says is
        // judged; nothing is rendered.
        let root = format!("/{}", crate::parts::marker(key));
        let mut checked = check_scoped(&file, text, targets, Scope::Part { key, root: &root });
        checked
            .findings
            .retain(|f| f.diagnostic.severity == Severity::Error);
        return checked;
    }
    let mut merged: Option<Checked> = None;
    for root in roots {
        let checked = check_scoped(&file, text, targets, Scope::Part { key, root });
        match &mut merged {
            None => merged = Some(checked),
            Some(all) => {
                for finding in checked.findings {
                    if !all.findings.contains(&finding) {
                        all.findings.push(finding);
                    }
                }
            }
        }
    }
    merged.unwrap_or_else(|| check(&file, text, targets))
}

/// ADR 0046 §9: a project template's part (`interfaces/<name>.html`,
/// relative to `ui/`), checked at every slot from the template that has no
/// part of its own, its findings merged; with none, a warning that it is
/// not rendered anywhere yet.
fn check_template(file: &str, name: &str, text: &str, targets: &Targets<'_>) -> Checked {
    let whole = |severity, message: String| Checked {
        file: file.to_owned(),
        controls: 0,
        bindings: 0,
        findings: vec![Finding {
            control: None,
            diagnostic: Diagnostic::at(severity, file, text, 0, message),
        }],
    };
    let Some(template) = crate::parts::template_of(name) else {
        return whole(
            Severity::Error,
            format!("{file} is no template part's name: it is ui/interfaces/<template>.html"),
        );
    };
    let keys = targets.panel.template_slots(template);
    let mut merged: Option<Checked> = None;
    for key in keys {
        for root in targets.panel.part_roots(key).unwrap_or_default() {
            let scope = Scope::Template {
                name: template,
                key,
                root,
            };
            let checked = check_scoped(file, text, targets, scope);
            match &mut merged {
                None => merged = Some(checked),
                Some(all) => {
                    for finding in checked.findings {
                        if !all.findings.contains(&finding) {
                            all.findings.push(finding);
                        }
                    }
                }
            }
        }
    }
    merged.unwrap_or_else(|| {
        whole(
            Severity::Warning,
            format!("{file}: no slot of the project starts from interface `{template}`, so it is not checked or shown"),
        )
    })
}
