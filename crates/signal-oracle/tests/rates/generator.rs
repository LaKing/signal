//! Random graphs at mixed rates.

use std::collections::BTreeSet;

use proptest::prelude::*;
use signal_core::{
    Curve, Direction, EventPayload, Feedthrough, InstanceAddress, ModuleDescriptor, PortAddress,
    PortShape, RateDivisor, Registry, SplitMix64,
};
use signal_graph::{CompositeDef, ConnectionDef, ExecutionPlan, Exports, InstanceDef, build_plan};
use signal_oracle::{Connection, Edit, ExternalEvent, Graph, Instance, Script, Swap};

use super::common::rates::{DIVISORS, SIZES, divided_type, vector_type};
use super::common::{Setup, shuffled};

pub(super) struct Rng(pub(super) SplitMix64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        (self.0.next_u64() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * ((self.0.next_u64() >> 11) as f64 / (1u64 << 53) as f64)
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            items.get(self.below(items.len()))
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub(super) name: String,
    pub(super) type_name: String,
    pub(super) parameters: Vec<(String, f64)>,
    /// A direct node reads lower ranks only (or state-output nodes).
    pub(super) rank: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Spec {
    pub(super) nodes: Vec<Node>,
    /// (from, to, scale)
    pub(super) connections: Vec<(String, String, Option<f64>)>,
}

/// A port: its node, name, shape, divisor and whether it is a parameter.
#[derive(Clone, Debug)]
pub(super) struct Port {
    pub(super) node: String,
    pub(super) name: &'static str,
    pub(super) shape: PortShape,
    pub(super) rate: u32,
    parameter: bool,
}

pub(super) fn descriptor(registry: &Registry, type_name: &str) -> ModuleDescriptor {
    registry.get(type_name).unwrap().descriptor
}

/// A type's divisor (its outputs' and parameters').
pub(super) fn rate(registry: &Registry, type_name: &str) -> u32 {
    descriptor(registry, type_name).rate().unwrap().get()
}

/// Whether a source port may feed a target port: equal shapes (a signal
/// into a parameter), divisors equal or one a multiple of the other; events
/// only at equal divisors.
fn joins(source: &Port, target: &Port) -> bool {
    let (s, t) = (source.rate, target.rate);
    let commensurate = s % t == 0 || t % s == 0;
    match (source.shape, target.parameter) {
        (PortShape::Events, _) => s == t && (target.parameter || target.shape == PortShape::Events),
        (PortShape::Signal, true) => commensurate,
        (_, true) => false,
        (shape, false) => shape == target.shape && commensurate,
    }
}

pub(super) struct Generator<'r> {
    pub(super) registry: &'r Registry,
    rng: Rng,
    /// Standard types at every divisor (no sink, latency or event ports
    /// beyond divisor 1), and the vector fixtures.
    types: Vec<String>,
    next_rank: usize,
    /// The next summing module's number (`s0`, `s1`, …).
    next_sum: usize,
}

impl Generator<'_> {
    fn state_output(&self, type_name: &str) -> bool {
        descriptor(self.registry, type_name).feedthrough == Feedthrough::StateOutput
    }

    /// A type: a vector fixture, a unit delay at some divisor (feedback),
    /// or anything else.
    fn pick_type(&mut self) -> String {
        let d = DIVISORS[self.rng.below(DIVISORS.len())];
        match self.rng.below(10) {
            0..=2 => {
                let kind = ["spread", "gain", "mix", "delay"][self.rng.below(4)];
                vector_type(kind, SIZES[self.rng.below(SIZES.len())], d)
            }
            3 => divided_type("std.unit_delay", d),
            _ => self.types[self.rng.below(self.types.len())].clone(),
        }
    }

    pub(super) fn node(&mut self, name: String, type_name: String) -> Node {
        let d = descriptor(self.registry, &type_name);
        let mut parameters = Vec::new();
        for p in d.parameters {
            if self.rng.chance(50) {
                let (lo, hi) = (p.range.min.max(-1e3), p.range.max.min(1e3));
                let value = match p.values {
                    // ADR 0043: a discrete parameter takes one of its values.
                    Some(values) if !values.is_empty() => {
                        let at = self.rng.between(0.0, values.len() as f64) as usize;
                        values[at.min(values.len() - 1)].value
                    }
                    _ if lo > hi => p.range.min,
                    _ => self.rng.between(lo, hi),
                };
                parameters.push((p.name.to_owned(), value));
            }
        }
        self.next_rank += 1;
        Node {
            name,
            type_name,
            parameters,
            rank: self.next_rank,
        }
    }

    pub(super) fn ports(&self, node: &Node, direction: Direction) -> Vec<Port> {
        let d = descriptor(self.registry, &node.type_name);
        let mut ports: Vec<Port> = d
            .ports
            .iter()
            .filter(|p| p.direction == direction)
            .map(|p| Port {
                node: node.name.clone(),
                name: p.name,
                shape: p.shape,
                rate: p.rate.get(),
                parameter: false,
            })
            .collect();
        if direction == Direction::In {
            ports.extend(d.parameters.iter().map(|p| Port {
                node: node.name.clone(),
                name: p.name,
                shape: PortShape::Signal,
                rate: p.rate.get(),
                parameter: true,
            }));
        }
        ports
    }

    pub(super) fn port(&self, spec: &Spec, dotted: &str, direction: Direction) -> Option<Port> {
        let (node, port) = dotted.split_once('.')?;
        let node = spec.nodes.iter().find(|n| n.name == node)?;
        self.ports(node, direction)
            .into_iter()
            .find(|p| p.name == port)
    }

    pub(super) fn sources(&self, spec: &Spec, target: &Node, port: &Port) -> Vec<String> {
        let mut found = Vec::new();
        for node in &spec.nodes {
            if node.rank >= target.rank && !self.state_output(&node.type_name) {
                continue;
            }
            for out in self.ports(node, Direction::Out) {
                if joins(&out, port) {
                    found.push(format!("{}.{}", out.node, out.name));
                }
            }
        }
        found
    }

    /// Connects each input and parameter of `node` to 0–2 sources; two
    /// distinct sources meet in a module ([`Generator::sum`]), never at the
    /// input (ADR 0054: one connection per input).
    pub(super) fn wire(&mut self, spec: &mut Spec, node: &Node) {
        for port in self.ports(node, Direction::In) {
            let count = match self.rng.below(10) {
                0..=2 => 0,
                3..=7 => 1,
                _ => 2,
            };
            let candidates = self.sources(spec, node, &port);
            let mut picked: Vec<String> = Vec::new();
            for _ in 0..count {
                let Some(from) = self.rng.pick(&candidates).cloned() else {
                    break;
                };
                if !picked.contains(&from) {
                    picked.push(from);
                }
            }
            let to = format!("{}.{}", node.name, port.name);
            match <[String; 2]>::try_from(picked) {
                Ok([a, b]) => self.sum(spec, node, &port, a, b, to),
                Err(picked) => {
                    if let Some(from) = picked.into_iter().next() {
                        self.connect(spec, from, to);
                    }
                }
            }
        }
    }

    /// Two sources `a` and `b` of `to` (`port` of `target`) through a
    /// module of their own at `port`'s divisor (ADR 0054): signals into a
    /// `std.add` (re-rated) or onto two of a `std.mix`'s inputs, vectors
    /// into a `vec.add` of their size, events onto two of a `std.merge`'s
    /// (events join at divisor 1 only), in a drawn order. A cross-rate
    /// source is converted into the module as it was into `to`. The module
    /// takes `target`'s rank, so it reads only what `target` may read. A
    /// signal and events (a parameter takes both) cannot meet: `a` alone.
    fn sum(
        &mut self,
        spec: &mut Spec,
        target: &Node,
        port: &Port,
        a: String,
        b: String,
        to: String,
    ) {
        const FOUR: [&str; 4] = ["a", "b", "c", "d"];
        if self.exclusive_taken(spec, &to) {
            return;
        }
        let shape = |g: &Self, from: &str| g.port(spec, from, Direction::Out).map(|p| p.shape);
        let (type_name, ports) = match (shape(self, &a), shape(self, &b), port.shape) {
            (Some(PortShape::Events), Some(PortShape::Events), _) => {
                let i = self.rng.below(4);
                let j = (i + 1 + self.rng.below(3)) % 4;
                ("std.merge".to_owned(), [FOUR[i], FOUR[j]])
            }
            (Some(PortShape::Vector(n)), Some(PortShape::Vector(_)), _) => {
                (vector_type("add", n, port.rate), ["a", "b"])
            }
            (Some(PortShape::Signal), Some(PortShape::Signal), _) if self.rng.chance(50) => {
                (divided_type("std.add", port.rate), ["a", "b"])
            }
            (Some(PortShape::Signal), Some(PortShape::Signal), _) => {
                let i = self.rng.below(4);
                let j = (i + 1 + self.rng.below(3)) % 4;
                (divided_type("std.mix", port.rate), [FOUR[i], FOUR[j]])
            }
            _ => {
                self.connect(spec, a, to);
                return;
            }
        };
        if self.registry.get(&type_name).is_none() {
            self.connect(spec, a, to);
            return;
        }
        let name = format!("s{}", self.next_sum);
        self.next_sum += 1;
        let mut node = self.node(name.clone(), type_name);
        node.rank = target.rank;
        spec.nodes.push(node);
        self.connect(spec, a, format!("{name}.{}", ports[0]));
        self.connect(spec, b, format!("{name}.{}", ports[1]));
        self.connect(spec, format!("{name}.out"), to);
    }

    fn connect(&mut self, spec: &mut Spec, from: String, to: String) {
        if spec
            .connections
            .iter()
            .any(|(f, t, _)| *f == from && *t == to)
            || self.exclusive_taken(spec, &to)
        {
            return;
        }
        let signal = self
            .port(spec, &from, Direction::Out)
            .is_some_and(|p| p.shape != PortShape::Events);
        let scale = match (signal, self.rng.below(4)) {
            (false, _) | (_, 0) => None,
            (_, 1) => Some(0.5),
            (_, 2) => Some(-1.0),
            _ => Some(self.rng.between(-2.0, 2.0)),
        };
        spec.connections.push((from, to, scale));
    }

    /// Whether an input exclusive with `to` (ADR 0033) is already
    /// connected: a plan refuses both.
    fn exclusive_taken(&self, spec: &Spec, to: &str) -> bool {
        let Some((node, port)) = to.split_once('.') else {
            return false;
        };
        let Some(node) = spec.nodes.iter().find(|n| n.name == node) else {
            return false;
        };
        self.registry
            .exclusive_pairs(&node.type_name)
            .filter_map(|(a, b)| match port {
                p if p == a => Some(b),
                p if p == b => Some(a),
                _ => None,
            })
            .any(|other| {
                let other = format!("{}.{other}", node.name);
                spec.connections.iter().any(|(_, t, _)| *t == other)
            })
    }

    /// Every signal (not vector) output, except the sink's.
    fn signal_outputs(&self, spec: &Spec) -> Vec<String> {
        spec.nodes
            .iter()
            .flat_map(|n| self.ports(n, Direction::Out))
            .filter(|p| p.shape == PortShape::Signal)
            .map(|p| format!("{}.{}", p.node, p.name))
            .collect()
    }

    /// The probe's inputs (divisor 1) from signal outputs of any divisor.
    fn wire_sink(&mut self, spec: &mut Spec) {
        spec.connections
            .retain(|(_, to, _)| !to.starts_with("out."));
        let outputs = self.signal_outputs(spec);
        let sink = spec.nodes.iter().find(|n| n.name == "out").unwrap().clone();
        for port in self.ports(&sink, Direction::In) {
            if self.rng.chance(90)
                && let Some(from) = self.rng.pick(&outputs).cloned()
            {
                self.connect(spec, from, format!("out.{}", port.name));
            }
        }
    }

    /// The divisors of `spec`'s cross-rate signal connections: (from, to
    /// divisor), each once.
    fn converted(&self, spec: &Spec) -> BTreeSet<(String, u32)> {
        spec.connections
            .iter()
            .filter_map(|(from, to, _)| {
                let s = self.port(spec, from, Direction::Out)?;
                let t = self.port(spec, to, Direction::In)?;
                (s.shape != PortShape::Events && s.rate != t.rate).then(|| (from.clone(), t.rate))
            })
            .collect()
    }
}

/// The converter of `from` (`node.port`) at divisor `t` (§16).
fn converter(from: &str, t: u32) -> String {
    let (node, port) = from.split_once('.').unwrap();
    format!("{node}/{port}_d{t}")
}

pub(super) fn address(name: &str) -> InstanceAddress {
    format!("/{name}").parse().unwrap()
}

pub(super) fn port_address(dotted: &str) -> PortAddress {
    let (node, port) = dotted.split_once('.').unwrap();
    PortAddress::new(&address(node), port).unwrap()
}

pub(super) fn composite(spec: &Spec) -> CompositeDef {
    CompositeDef {
        seed: None,
        name: "project".to_owned(),
        instances: spec
            .nodes
            .iter()
            .map(|n| InstanceDef {
                name: n.name.clone(),
                module: n.type_name.clone(),
                parameters: n.parameters.iter().cloned().collect(),
                scope: None,
            })
            .collect(),
        connections: spec
            .connections
            .iter()
            .map(|(from, to, scale)| ConnectionDef {
                from: from.clone(),
                to: to.clone(),
                scale: *scale,
            })
            .collect(),
        exports: Exports::default(),
        sleep: Vec::new(),
    }
}

/// The oracle's graph: the spec itself (no converters), shuffled.
pub(super) fn graph(spec: &Spec, version: u64, seed: u64) -> Graph {
    let instances = spec
        .nodes
        .iter()
        .map(|n| Instance {
            address: address(&n.name),
            type_name: n.type_name.clone(),
            parameters: n.parameters.clone(),
            stream: None,
        })
        .collect();
    let connections = spec
        .connections
        .iter()
        .map(|(from, to, scale)| Connection {
            from: port_address(from),
            to: port_address(to),
            scale: scale.unwrap_or(1.0),
        })
        .collect();
    Graph {
        version,
        instances: shuffled(instances, seed),
        connections: shuffled(connections, !seed),
        sleep: Vec::new(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Draw {
    pub(super) seed: u64,
    pub(super) instances: usize,
    pub(super) frames: u64,
    pub(super) rate: u32,
    pub(super) swaps: usize,
}

pub(super) fn draw() -> impl Strategy<Value = Draw> {
    (
        any::<u64>(),
        3usize..=9,
        256u64..=2048,
        prop_oneof![Just(1_000u32), Just(4_000), Just(48_000)],
        0usize..=2,
    )
        .prop_map(|(seed, instances, frames, rate, swaps)| Draw {
            seed,
            instances,
            frames,
            rate,
            swaps,
        })
}

/// What a case is about, for the coverage test.
#[derive(Default)]
pub(super) struct Notes {
    /// Converters suspended before the swap that removes them.
    pub(super) suspended_converters: usize,
    /// Swaps that cut a cross-rate connection.
    pub(super) cuts: usize,
    /// Removed nodes that fed a converter at a divisor above 1.
    pub(super) removed_sources: usize,
}

pub(super) struct Case {
    pub(super) plan: ExecutionPlan,
    pub(super) swaps: Vec<ExecutionPlan>,
    pub(super) graph: Graph,
    pub(super) script: Script,
    pub(super) notes: Notes,
}

pub(super) fn build(registry: &Registry, draw: &Draw) -> Case {
    let mut types: Vec<String> = registry
        .iter()
        .map(|t| t.descriptor)
        .filter(|d| {
            d.sink.is_none()
                // ADR 0038 §7: a source reads per frame (its own test,
                // `tests/sources.rs`), never at a divided rate.
                && d.source.is_none()
                && d.latency.is_none()
                && (d.type_name.starts_with("std.") || d.type_name.starts_with('d'))
                // M2.8-7: the standard types at divisor 1 without vector
                // ports, as before; the visual-rate and bridge types are
                // covered by their own tests.
                && (!d.type_name.starts_with("std.")
                    || (d.rate() == Some(RateDivisor::ONE)
                        && d.ports.iter().all(|p| !matches!(p.shape, PortShape::Vector(_)))))
        })
        .map(|d| d.type_name.to_owned())
        .collect();
    types.sort();
    let mut g = Generator {
        registry,
        rng: Rng(SplitMix64::new(draw.seed)),
        types,
        next_rank: 0,
        next_sum: 0,
    };
    let fade = ((u64::from(draw.rate) * 5 + 500) / 1000).max(1);
    let mut notes = Notes::default();

    let mut spec = Spec::default();
    for k in 0..draw.instances {
        let type_name = g.pick_type();
        let node = g.node(format!("n{k}"), type_name);
        spec.nodes.push(node);
    }
    for k in 0..spec.nodes.len() {
        let node = spec.nodes[k].clone();
        g.wire(&mut spec, &node);
    }
    let mut sink = g.node("out".to_owned(), "oracle.probe".to_owned());
    sink.rank = usize::MAX;
    spec.nodes.push(sink);
    g.wire_sink(&mut spec);

    let mut specs = vec![spec];
    let mut swap_frames = Vec::new();
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let mut edits = Vec::new();
    let mut at = 1 + g.rng.below(draw.frames as usize / 2) as u64;
    for k in 0..draw.swaps {
        let mut next = specs.last().unwrap().clone();
        let movable: Vec<String> = next
            .nodes
            .iter()
            .filter(|n| n.name != "out")
            .map(|n| n.name.clone())
            .collect();
        let mut frame = at;
        match g.rng.below(4) {
            0 => {
                let type_name = g.pick_type();
                let node = g.node(format!("a{k}"), type_name);
                next.nodes.push(node.clone());
                g.wire(&mut next, &node);
                g.wire_sink(&mut next);
            }
            1 if movable.len() > 1 => {
                let name = g.rng.pick(&movable).unwrap().clone();
                let first = specs[0].nodes.iter().any(|n| n.name == name);
                if first && !changed.contains(&name) && g.rng.chance(50) {
                    edits.push(Edit {
                        frame: at,
                        instance: address(&name),
                        resume: false,
                    });
                    frame = at + fade;
                }
                let prefix = format!("{name}.");
                if g.converted(&next)
                    .iter()
                    .any(|(from, t)| from.starts_with(&prefix) && *t > 1)
                {
                    notes.removed_sources += 1;
                }
                changed.insert(name.clone());
                next.nodes.retain(|n| n.name != name);
                next.connections
                    .retain(|(f, t, _)| !f.starts_with(&prefix) && !t.starts_with(&prefix));
                g.wire_sink(&mut next);
            }
            // Cut a cross-rate connection's converter: every connection of
            // its source port to targets at its divisor.
            2 => {
                let cut: Vec<(String, u32)> = g.converted(&next).into_iter().collect();
                if let Some((from, t)) = g.rng.pick(&cut).cloned() {
                    notes.cuts += 1;
                    let name = converter(&from, t);
                    let existed = g.converted(&specs[0]).contains(&(from.clone(), t));
                    if existed && !changed.contains(&name) && g.rng.chance(50) {
                        edits.push(Edit {
                            frame: at,
                            instance: address(&name),
                            resume: false,
                        });
                        frame = at + fade;
                        notes.suspended_converters += 1;
                    }
                    changed.insert(name);
                    let joined: Vec<String> = next
                        .connections
                        .iter()
                        .filter(|(f, to, _)| {
                            *f == from
                                && g.port(&next, to, Direction::In)
                                    .is_some_and(|p| p.rate == t)
                        })
                        .map(|(_, to, _)| to.clone())
                        .collect();
                    next.connections
                        .retain(|(f, to, _)| !(*f == from && joined.contains(to)));
                }
            }
            _ => {
                if let Some(name) = g.rng.pick(&movable).cloned() {
                    let to = format!("{name}.");
                    next.connections.retain(|(_, t, _)| !t.starts_with(&to));
                    let node = next.nodes.iter().find(|n| n.name == name).unwrap().clone();
                    g.wire(&mut next, &node);
                }
                g.wire_sink(&mut next);
            }
        }
        if frame >= draw.frames {
            break;
        }
        swap_frames.push(frame);
        specs.push(next);
        at = frame + 1 + g.rng.below(draw.frames as usize / 4 + 1) as u64;
    }

    // At least three ticks of the slowest divisor.
    let slowest = specs
        .iter()
        .flat_map(|s| &s.nodes)
        .map(|n| rate(registry, &n.type_name))
        .max()
        .unwrap_or(1);
    let frames = draw.frames.max(3 * u64::from(slowest));

    let stable: Vec<String> = specs[0]
        .nodes
        .iter()
        .map(|n| n.name.clone())
        .filter(|n| !changed.contains(n))
        .collect();
    for _ in 0..g.rng.below(3) {
        let Some(name) = g.rng.pick(&stable).cloned() else {
            break;
        };
        if edits.iter().any(|e| e.instance == address(&name)) {
            continue;
        }
        let s = g.rng.below(frames as usize) as u64;
        edits.push(Edit {
            frame: s,
            instance: address(&name),
            resume: false,
        });
        if g.rng.chance(70) {
            let r = s + 1 + g.rng.below(2 * fade as usize + 80) as u64;
            if r < frames {
                edits.push(Edit {
                    frame: r,
                    instance: address(&name),
                    resume: true,
                });
            }
        }
    }
    edits.sort_by_key(|e| e.frame);

    let mut targets = Vec::new();
    for node in &specs[0].nodes {
        for port in g.ports(node, Direction::In) {
            if port.parameter || port.shape == PortShape::Events {
                targets.push(format!("{}.{}", port.node, port.name));
            }
        }
    }
    let mut events = Vec::new();
    for sequence in 1..=g.rng.below(13) as u64 {
        let Some(target) = g.rng.pick(&targets).cloned() else {
            break;
        };
        let payload = match g.rng.below(5) {
            0 | 1 => EventPayload::Set(g.rng.between(-2.0, 2.0)),
            2 | 3 => EventPayload::Ramp {
                to: g.rng.between(-2.0, 2.0),
                frames: g.rng.below(200) as u64,
                curve: Curve::Linear,
            },
            _ => EventPayload::Trigger,
        };
        events.push(ExternalEvent {
            frame: g.rng.below(frames as usize) as u64,
            sequence,
            target: port_address(&target),
            payload,
        });
    }

    let plans: Vec<ExecutionPlan> = specs
        .iter()
        .enumerate()
        .map(|(v, spec)| {
            build_plan(&composite(spec), &[], registry, v as u64 + 1)
                .unwrap_or_else(|e| panic!("an invalid generated graph: {e:?}\n{spec:?}"))
        })
        .collect();
    let script = Script {
        inputs: Vec::new(),
        sample_rate: draw.rate,
        seed: draw.seed ^ 0x5eed,
        frames,
        events,
        edits,
        swaps: swap_frames
            .iter()
            .zip(&specs[1..])
            .enumerate()
            .map(|(k, (&frame, spec))| Swap {
                frame,
                graph: graph(spec, k as u64 + 2, draw.seed.wrapping_add(k as u64)),
            })
            .collect(),
    };
    let mut plans = plans.into_iter();
    Case {
        plan: plans.next().unwrap(),
        swaps: plans.collect(),
        graph: graph(&specs[0], 1, draw.seed),
        script,
        notes,
    }
}

/// Three engine configurations: block sizes, threads (the first more than
/// one) and partitions.
pub(super) fn setups(seed: u64, frames: u64) -> Vec<Setup> {
    let mut rng = Rng(SplitMix64::new(seed ^ 0xb10c));
    (0..3)
        .map(|k| {
            let block = match rng.below(3) {
                0 => *rng.pick(&[1usize, 2, 3, 7, 64, 128, 256]).unwrap(),
                _ => 1 + rng.below(256),
            };
            let threads = if k == 0 {
                *rng.pick(&[2usize, 3, 4, 8]).unwrap()
            } else {
                *rng.pick(&[1usize, 2, 4, 8]).unwrap()
            };
            let splits = (0..rng.below(9))
                .map(|_| 1 + rng.below(frames as usize - 1) as u64)
                .collect();
            Setup {
                block,
                threads,
                splits,
            }
        })
        .collect()
}
