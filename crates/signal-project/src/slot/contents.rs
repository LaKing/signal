//! A project's slots, level by level: what each holds, and its ports.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::Registry;
use signal_graph::CompositeDef;

use super::definition::resolve_def;

use super::types::Ports;
use super::{SlotKey, SlotResolution};
use crate::Project;
use crate::diagnostic::{Diagnostic, Severity};
use crate::locate::{DefSpans, Location, SourceMap};

/// What resolving one definition's slots gives.
pub(super) struct Resolved {
    pub(super) def: CompositeDef,
    pub(super) spans: DefSpans,
    pub(super) resolutions: Vec<SlotResolution>,
    pub(super) errors: Vec<(usize, usize, String)>,
    pub(super) warnings: Vec<(usize, usize, String)>,
    /// The definition's exports left out because the slot port behind them
    /// is unmatched or the slot empty: an instance's wires on them are left
    /// out too, as a wire on that slot port would be.
    pub(super) vanished: Vec<String>,
    /// ADR 0044 §5: the composites its polyphonic slots generated.
    pub(super) generated: Vec<CompositeDef>,
}

/// The exports each definition lost to an unmatched or empty slot.
pub(super) type Vanished = BTreeMap<String, BTreeSet<String>>;

impl Project {
    /// ADR 0037 §6: every loaded slot of the project's own files (its root
    /// and its composites) with what decides "the same content": the
    /// canonical folder of a project it loads, else the module reference
    /// its `load` resolves to. Two values that differ make a Replace.
    pub(crate) fn slot_contents(&self) -> BTreeMap<SlotKey, String> {
        let mut found = BTreeMap::new();
        let defs = std::iter::once(("", &self.root, &self.spans.root)).chain(
            self.composites
                .iter()
                .filter_map(|c| Some((c.name.as_str(), c, self.spans.composites.get(&c.name)?))),
        );
        for (name, def, spans) in defs {
            for (slot, content) in &spans.contents {
                if content.slot.as_ref().is_none_or(|s| s.load.is_none()) {
                    continue;
                }
                let Some(instance) = def.instances.iter().find(|i| i.name == *slot) else {
                    continue;
                };
                let mut canonical = match &content.included {
                    Some(dir) => format!("project {}", dir.display()),
                    None => format!("module {}", instance.module),
                };
                // ADR 0044 §8: mono ↔ poly moves the content to other
                // addresses, so it is a Replace; a change of N is not.
                if content.slot.as_ref().is_some_and(|s| s.voices.is_some()) {
                    canonical.push_str(" in voices");
                }
                found.insert((name.to_owned(), slot.clone()), canonical);
            }
        }
        found
    }

    /// What a loaded slot's content plays, as text: the plan of its content
    /// alone, instantiated under the slot's name with the values set on it
    /// (the flattened instances, their types, parameters and wiring at their
    /// addresses), whatever the definition it loads is called. Patterns are
    /// left out: a changed table between two otherwise equal contents is an
    /// ordinary edit, which swaps it in under the survivors. Two `load`s
    /// with equal texts play the same: making an own copy of the content
    /// under another name is no Replace (ADR 0037 Notes). `None` when the slot is not loaded or does not plan.
    pub(crate) fn slot_content_plan(&self, key: &SlotKey, registry: &Registry) -> Option<String> {
        let (def, slot) = key;
        let level = if def.is_empty() {
            &self.root
        } else {
            self.composites.iter().find(|c| c.name == *def)?
        };
        let instance = level.instances.iter().find(|i| i.name == *slot)?.clone();
        let mut definitions = self.definitions();
        let mut errors = Vec::new();
        definitions.extend(self.tapped(registry, &mut errors));
        let root = CompositeDef {
            name: String::new(),
            instances: vec![instance],
            ..CompositeDef::default()
        };
        let plan = signal_graph::build_plan(&root, &definitions, registry, 0).ok()?;
        // ADR 0044 §8: mono ↔ poly moves the content to other addresses, so
        // the two never play alike (review of 8f01c59: the plan of the
        // written instance alone did not show it).
        let spans = if def.is_empty() {
            Some(&self.spans.root)
        } else {
            self.spans.composites.get(def)
        };
        let poly = spans
            .and_then(|s| s.contents.get(slot))
            .and_then(|c| c.slot.as_ref())
            .is_some_and(|s| s.voices.is_some());
        let text = serde_json::to_string(&plan).ok()?;
        Some(if poly { format!("voices {text}") } else { text })
    }

    /// This project with the slots `slots` unloaded: their content gone
    /// from the plan, and their files written as `slot.unload` writes
    /// them (`load` and `seed` removed), so the result is a project its
    /// own files say. What a Replace plays between its unload and its load
    /// (ADR 0037 §6). A key naming no slot is skipped.
    pub(crate) fn with_slots_emptied(&self, slots: &[SlotKey]) -> Project {
        let mut project = self.clone();
        for (def, slot) in slots {
            let found = if def.is_empty() {
                Some((&mut project.root, &mut project.spans.root))
            } else {
                project
                    .composites
                    .iter_mut()
                    .find(|c| c.name == *def)
                    .zip(project.spans.composites.get_mut(def))
            };
            let Some((composite, spans)) = found else {
                continue;
            };
            let Some(content) = spans.contents.get_mut(slot) else {
                continue;
            };
            if let Some(written) = &mut content.slot {
                written.load = None;
            }
            content.included = None;
            content.seed = None;
            composite.instances.retain(|i| i.name != *slot);
            let file = spans.file;
            project
                .content
                .entries
                .retain(|e| !(e.def == *def && e.instance == *slot));
            if let Some(source) = project.files.get_mut(file)
                && let Some(text) = crate::patch::unloaded_text(&source.text, slot)
            {
                source.text = text;
            }
        }
        project
    }

    /// ADR 0037 §4–5: every slot of `root` and of `defs` resolved into an
    /// ordinary instance of its content, or into nothing for an empty
    /// slot, with the wires on matched ports renamed to the content's names
    /// and the others left out; `spans` follow the renaming, so graph
    /// errors are still located at the wires as written. Every wire on a
    /// slot is checked against its interface first, loaded or not.
    pub(crate) fn resolve_slots(
        &self,
        root: &mut CompositeDef,
        defs: &mut Vec<CompositeDef>,
        spans: &mut SourceMap,
        registry: &Registry,
        errors: &mut Vec<Diagnostic>,
        warnings: &mut Vec<Diagnostic>,
    ) -> Vec<SlotResolution> {
        let has_slots = |spans: &DefSpans| spans.contents.values().any(|c| c.slot.is_some());
        let written_root = root.clone();
        let written: Vec<CompositeDef> = defs.to_vec();
        // Content may itself hold slots: resolve until the definitions the
        // matching reads stop changing (a nesting guard bounds it).
        let mut snapshot: Vec<CompositeDef> = written.clone();
        let mut last: Vec<(Option<usize>, Resolved)> = Vec::new();
        let mut vanished = Vanished::new();
        for _ in 0..=crate::MAX_DEPTH + 1 {
            let touched = |def: &CompositeDef, spans: &DefSpans| {
                has_slots(spans)
                    || def
                        .instances
                        .iter()
                        .any(|i| vanished.contains_key(&i.module))
            };
            let mut ports = Ports {
                registry,
                cache: BTreeMap::new(),
            };
            let mut results = Vec::new();
            if touched(&written_root, &self.spans.root) {
                let resolved = resolve_def(
                    &written_root,
                    &self.spans.root,
                    &snapshot,
                    &mut ports,
                    "",
                    &vanished,
                );
                results.push((None, resolved));
            }
            for (index, def) in written.iter().enumerate() {
                let Some(def_spans) = self.spans.composites.get(&def.name) else {
                    continue;
                };
                if touched(def, def_spans) {
                    let resolved =
                        resolve_def(def, def_spans, &snapshot, &mut ports, &def.name, &vanished);
                    results.push((Some(index), resolved));
                }
            }
            let mut next = written.clone();
            for (index, resolved) in &results {
                if let Some(index) = index
                    && let Some(def) = next.get_mut(*index)
                {
                    *def = resolved.def.clone();
                }
            }
            // ADR 0044 §5: what a polyphonic slot's host is made of.
            next.extend(
                results
                    .iter()
                    .flat_map(|(_, r)| r.generated.iter().cloned()),
            );
            let lost: Vanished = results
                .iter()
                .filter_map(|(index, r)| {
                    let def = written.get((*index)?)?;
                    (!r.vanished.is_empty())
                        .then(|| (def.name.clone(), r.vanished.iter().cloned().collect()))
                })
                .collect();
            let stable = next == snapshot && lost == vanished;
            snapshot = next;
            vanished = lost;
            last = results;
            if stable {
                break;
            }
        }
        let mut resolutions = Vec::new();
        for (index, resolved) in last {
            defs.extend(resolved.generated.iter().cloned());
            for (file, offset, message) in resolved.errors {
                let diagnostic =
                    self.diagnostic(Severity::Error, Location { file, offset }, message);
                if !errors.contains(&diagnostic) {
                    errors.push(diagnostic);
                }
            }
            for (file, offset, message) in resolved.warnings {
                let diagnostic =
                    self.diagnostic(Severity::Warning, Location { file, offset }, message);
                if !warnings.contains(&diagnostic) {
                    warnings.push(diagnostic);
                }
            }
            match index {
                None => {
                    *root = resolved.def;
                    spans.root = resolved.spans;
                }
                Some(index) => {
                    if let Some(def) = defs.get_mut(index) {
                        spans.composites.insert(def.name.clone(), resolved.spans);
                        *def = resolved.def;
                    }
                }
            }
            resolutions.extend(resolved.resolutions.into_iter().map(|mut r| {
                for id in &self.content.ids {
                    let id = format!("{id}/");
                    r.slot = r.slot.replace(&id, "");
                    if let Some(voices) = r.voices.as_mut() {
                        voices.definition = voices.definition.replace(&id, "");
                    }
                    for port in &mut r.interface.ports {
                        if let Some(from) = port.auto.as_mut().and_then(|a| a.from.port.as_mut()) {
                            *from = from.replace(&id, "");
                        }
                    }
                }
                r
            }));
        }
        resolutions
    }
}
