use signal_core::Registry;
use signal_graph::CompositeDef;
use signal_project::{Project, SourceFile};

use super::graphs::{KICK, kick_project, plan_of, project_text, voices_graph};
use crate::Failure;

fn ok<T>(result: Result<T, Failure>) -> T {
    result.unwrap_or_else(|_| panic!("a bench helper failed"))
}

/// The written project is the bench's voices graph, instance for
/// instance and connection for connection.
#[test]
fn the_written_project_is_the_voices_graph() {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    let kick = ok(kick_project());
    for n in [1, 3, 17] {
        let root = ok(voices_graph(&kick.root, n));
        let text = ok(project_text("kick-voices", 96_000, 42, n, &root));
        let mut files: Vec<SourceFile> = KICK
            .iter()
            .filter(|(path, _)| *path != "project.toml")
            .map(|(path, text)| SourceFile {
                path: (*path).to_owned(),
                text: (*text).to_owned(),
            })
            .collect();
        files.push(SourceFile {
            path: "project.toml".to_owned(),
            text,
        });
        let written = Project::from_sources(files).unwrap();
        let sorted = |c: &CompositeDef| {
            let mut instances = c.instances.clone();
            instances.sort_by(|a, b| a.name.cmp(&b.name));
            let mut connections = c.connections.clone();
            connections.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
            (instances, connections)
        };
        assert_eq!(sorted(&written.root), sorted(&root), "{n} voices");
        assert_eq!((written.sample_rate, written.seed), (96_000, 42));
        let planned = written.plan(&registry).unwrap().plan;
        let reference = ok(plan_of(&root, &kick.composites, &registry));
        assert_eq!(planned.instances.len(), reference.instances.len());
    }
}
