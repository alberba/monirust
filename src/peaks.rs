//! What a point of a history graph says: the time it stands for, its value and
//! the apps that used the most then.
//!
//! The apps come from the process list a refresh has already read. Nothing
//! here reads anything, and the hidden sampler has no list to give.

use std::cmp::Ordering;
use std::rc::Rc;

use crate::format::{self, MISSING};
use crate::history::{MAX_SERIES, Reading};
use crate::monitor::{Monitor, TrackedGroup};
use crate::texts;
use crate::views::GraphKind;

/// Apps kept for each point.
pub const TOP: usize = 3;

/// The apps that used the most at one point, largest first. The names are
/// shared with the monitor's groups, so a point allocates nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Top {
    names: [Option<Rc<str>>; TOP],
    figures: [f32; TOP],
    /// Whether macOS disclosed the figure of any app at all.
    disclosed: bool,
}

impl Top {
    /// The largest of `apps`, by a single pass that keeps three. Those under
    /// `floor`, which would read as zero, are left out.
    fn of<'a>(apps: impl Iterator<Item = (&'a Rc<str>, Option<f32>)>, floor: f32) -> Self {
        let mut best: [Option<(&Rc<str>, f32)>; TOP] = [None; TOP];
        let mut disclosed = false;
        for (name, figure) in apps {
            let Some(figure) = figure.filter(|figure| figure.is_finite()) else {
                continue;
            };
            disclosed = true;
            if figure < floor {
                continue;
            }
            // Equal figures go by name: the groups come in no fixed order.
            let place = best.iter().position(|held| {
                held.is_none_or(|(other, held)| match figure.total_cmp(&held) {
                    Ordering::Equal => name < other,
                    order => order.is_gt(),
                })
            });
            if let Some(place) = place {
                best[place..].rotate_right(1);
                best[place] = Some((name, figure));
            }
        }
        Top {
            names: best.map(|held| held.map(|(name, _)| Rc::clone(name))),
            figures: best.map(|held| held.map_or(0.0, |(_, figure)| figure)),
            disclosed,
        }
    }

    /// The groups of the table that use the most of what `kind` plots. The
    /// graph is of the whole Mac, so neither the search nor the hide options
    /// change them.
    pub fn read(kind: GraphKind, monitor: &Monitor) -> Self {
        let (figure, floor): (fn(&TrackedGroup) -> Option<f32>, f32) = match kind {
            GraphKind::Cpu => (TrackedGroup::readable_cpu, 0.05),
            GraphKind::Memory => (
                |group| group.readable_memory().map(|bytes| bytes as f32),
                1.0,
            ),
            GraphKind::Disk => (
                |group| sum(group.readable_read_rate(), group.readable_write_rate()),
                0.5,
            ),
            GraphKind::Network => (
                |group| {
                    sum(
                        group.readable_network_sent_rate(),
                        group.readable_network_received_rate(),
                    )
                },
                0.5,
            ),
            GraphKind::Power => (TrackedGroup::readable_power, 0.005),
            GraphKind::Gpu => (TrackedGroup::readable_gpu, 0.05),
        };
        Top::of(
            monitor
                .groups()
                .map(|group| (&group.shown_name, figure(group))),
            floor,
        )
    }

    fn apps(&self) -> impl Iterator<Item = (&Rc<str>, f32)> {
        self.names.iter().flatten().zip(self.figures)
    }
}

/// The sum of what is known of two figures.
fn sum(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
}

/// Where a point of a graph comes from.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Moment {
    /// No reading was taken for it with the window visible: the graph fills
    /// it in.
    #[default]
    Between,
    /// A reading was taken, without a figure.
    Unmeasured,
    Asleep,
    /// Read with the window out of sight, when only the machine's counters
    /// are.
    Hidden,
    /// Filled in up to one of those, or read out of sight without a figure.
    HiddenBetween,
    Seen(Top),
}

/// A point in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Description {
    pub value: String,
    pub apps: Vec<(Rc<str>, String)>,
    pub note: &'static str,
}

impl Description {
    pub fn new(kind: GraphKind, reading: Reading, moment: &Moment, decimal: char) -> Self {
        let note = match moment {
            Moment::Between => texts::POINT_BETWEEN,
            Moment::Unmeasured => texts::POINT_UNMEASURED,
            Moment::Asleep => texts::POINT_ASLEEP,
            Moment::Hidden | Moment::HiddenBetween => texts::POINT_HIDDEN,
            Moment::Seen(top) if !top.disclosed => texts::POINT_UNDISCLOSED,
            Moment::Seen(top) if top.names[0].is_none() => texts::POINT_IDLE,
            Moment::Seen(_) => match kind {
                GraphKind::Cpu => texts::POINT_CPU,
                GraphKind::Memory => texts::POINT_MEMORY,
                GraphKind::Gpu => texts::POINT_GPU,
                GraphKind::Disk | GraphKind::Network | GraphKind::Power => texts::POINT_APPS,
            },
        };
        let value = match moment {
            Moment::Hidden | Moment::Seen(_) => value(kind, reading, decimal),
            Moment::Between | Moment::HiddenBetween | Moment::Unmeasured | Moment::Asleep => {
                MISSING.to_owned()
            }
        };
        let apps = match moment {
            Moment::Seen(top) => top
                .apps()
                .map(|(name, figure)| (Rc::clone(name), app_figure(kind, figure, decimal)))
                .collect(),
            _ => Vec::new(),
        };
        Description {
            value,
            apps,
            note: note.get(),
        }
    }

    /// All of it in one line, for VoiceOver.
    pub fn spoken(&self, time: &str) -> String {
        let mut out = format!("{time}, {}. ", self.value);
        for (name, figure) in &self.apps {
            out.push_str(&format!("{name}: {figure}. "));
        }
        out + self.note
    }
}

fn value(kind: GraphKind, reading: Reading, decimal: char) -> String {
    let series = kind.spec().series.min(MAX_SERIES);
    let total: f32 = reading.values[..series].iter().sum();
    match kind {
        GraphKind::Cpu => texts::point_cpu(format!("{total:.0}")),
        GraphKind::Gpu => texts::point_gpu(format!("{total:.0}")),
        GraphKind::Memory => match reading.ink {
            0 => texts::PRESSURE_NORMAL,
            1 => texts::PRESSURE_WARNING,
            _ => texts::PRESSURE_CRITICAL,
        }
        .to_string(),
        GraphKind::Disk | GraphKind::Network => texts::point_total(format::rate(total, decimal)),
        GraphKind::Power => format::readable_power(total, decimal),
    }
}

fn app_figure(kind: GraphKind, figure: f32, decimal: char) -> String {
    let mut out = String::new();
    match kind {
        GraphKind::Cpu | GraphKind::Gpu => return format::percent(figure, decimal),
        GraphKind::Memory => format::Memory::new(figure as u64).write(&mut out, decimal),
        GraphKind::Disk | GraphKind::Network => return format::rate(figure, decimal),
        GraphKind::Power => format::Power::new(figure).write(&mut out, decimal),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Asleep, History, Slots};
    use crate::lang::{Lang, with};

    fn top(apps: &[(&str, Option<f32>)]) -> Top {
        let apps: Vec<(Rc<str>, Option<f32>)> = apps
            .iter()
            .map(|&(name, figure)| (Rc::from(name), figure))
            .collect();
        Top::of(apps.iter().map(|(name, figure)| (name, *figure)), 0.05)
    }

    fn names(top: &Top) -> Vec<(&str, f32)> {
        top.apps().map(|(name, figure)| (&**name, figure)).collect()
    }

    #[test]
    fn the_three_largest_are_kept_in_order() {
        let apps = [
            ("Atlas", Some(4.0)),
            ("Birch", Some(90.0)),
            ("Cedar", None),
            ("Delta", Some(f32::NAN)),
            ("Ember", Some(12.0)),
            ("Fjord", Some(0.01)),
            ("Grove", Some(7.0)),
        ];
        let expected = [("Birch", 90.0), ("Ember", 12.0), ("Grove", 7.0)];
        let mut reversed = apps;
        reversed.reverse();
        assert_eq!(names(&top(&apps)), expected);
        assert_eq!(names(&top(&reversed)), expected);
    }

    #[test]
    fn equal_figures_go_by_name_whatever_their_order() {
        let a = [("D", 5.0), ("B", 5.0), ("C", 5.0), ("A", 5.0)].map(|(n, f)| (n, Some(f)));
        let mut b = a;
        b.reverse();
        assert_eq!(names(&top(&a)), [("A", 5.0), ("B", 5.0), ("C", 5.0)]);
        assert_eq!(top(&a), top(&b));
    }

    #[test]
    fn names_are_shared_with_the_group() {
        let name: Rc<str> = Rc::from("Atlas");
        let point = Top::of([(&name, Some(1.0))].into_iter(), 0.0);
        assert!(Rc::ptr_eq(&name, point.apps().next().unwrap().0));

        // And let go of when the graph is emptied or the point leaves it.
        let mut history = History::with_capacity(2);
        let one = Slots {
            asleep: 0,
            awake: 1,
        };
        let record = |history: &mut History, moment| {
            history.record(one, Reading::default(), Asleep::Zero, moment);
        };
        record(&mut history, Moment::Seen(point.clone()));
        assert_eq!(Rc::strong_count(&name), 3);
        history.clear();
        assert_eq!(Rc::strong_count(&name), 2);
        record(&mut history, Moment::Seen(point.clone()));
        record(&mut history, Moment::Hidden);
        record(&mut history, Moment::Hidden);
        assert_eq!(Rc::strong_count(&name), 2);
    }

    #[test]
    fn idle_and_undisclosed_are_told_apart() {
        let cpu = |top| {
            Description::new(
                GraphKind::Cpu,
                Reading::new(&[1.0], 0),
                &Moment::Seen(top),
                '.',
            )
        };
        assert_eq!(cpu(top(&[("Atlas", Some(0.0))])).note, texts::POINT_IDLE.en);
        assert_eq!(
            cpu(top(&[("Atlas", None)])).note,
            texts::POINT_UNDISCLOSED.en
        );
    }

    #[test]
    fn a_seen_point_says_its_value_apps_and_limits() {
        let moment = Moment::Seen(top(&[("Atlas", Some(312.44)), ("Birch", Some(1.0))]));
        let reading = Reading::new(&[60.0, 11.2], 0);
        let en = Description::new(GraphKind::Cpu, reading, &moment, '.');
        assert_eq!(
            en.spoken("18:32:14"),
            "18:32:14, 71 % CPU. Atlas: 312.4 %. Birch: 1.0 %. \
             In apps, 100 % is one core. Only what macOS discloses is counted."
        );
        with(Lang::Es, || {
            let es = Description::new(GraphKind::Cpu, reading, &moment, ',');
            assert_eq!(es.value, "71 % de CPU");
            assert_eq!(es.apps[0].1, "312,4 %");
            assert_eq!(
                es.note,
                "En las apps, 100 % es un núcleo. Solo cuenta lo que macOS deja ver."
            );
        });
    }

    #[test]
    fn a_point_of_the_gpu_says_what_all_of_it_is() {
        let moment = Moment::Seen(top(&[("Atlas", Some(61.25)), ("Birch", Some(9.0))]));
        let point = || Description::new(GraphKind::Gpu, Reading::new(&[74.0], 0), &moment, ',');
        assert_eq!(point().value, "74 % GPU");
        assert_eq!(
            point().note,
            "In apps, 100 % is the whole GPU. Only what macOS discloses is counted."
        );
        with(Lang::Es, || {
            assert_eq!(point().value, "74 % de GPU");
            assert_eq!(point().apps[0].1, "61,3 %");
            assert!(
                point()
                    .note
                    .starts_with("En las apps, 100 % es toda la GPU.")
            );
        });
    }

    #[test]
    fn each_graph_uses_its_own_units() {
        let gb = 1024.0 * 1024.0 * 1024.0;
        let moment = Moment::Seen(top(&[("Atlas", Some(gb))]));
        let text = |kind, reading| {
            let point = Description::new(kind, reading, &moment, '.');
            (point.value, point.apps[0].1.clone())
        };
        let two = Reading::new(&[1024.0, 2048.0], 0);
        for kind in [GraphKind::Disk, GraphKind::Network] {
            let (value, app) = text(kind, two);
            assert_eq!(value, "3.0 KB/s in total");
            assert_eq!(app, "1.00 GB/s");
        }
        let (value, _) = text(GraphKind::Power, Reading::new(&[5.21], 0));
        assert_eq!(value, "5.21 W, readable processes only");
        for (ink, words) in [
            (0, "Normal pressure"),
            (1, "High pressure"),
            (2, "Critical pressure"),
        ] {
            let (value, app) = text(GraphKind::Memory, Reading::new(&[40.0], ink));
            assert_eq!(value, words);
            assert_eq!(app, "1.00 GB");
        }
        let memory = Description::new(GraphKind::Memory, two, &moment, '.');
        assert!(memory.note.contains("not necessarily the cause"));
    }

    #[test]
    fn points_that_were_not_read_show_no_value_and_say_why() {
        let reading = Reading::new(&[71.0], 0);
        let text = |moment| Description::new(GraphKind::Cpu, reading, &moment, '.');
        for (moment, note) in [
            (Moment::Between, texts::POINT_BETWEEN),
            (Moment::HiddenBetween, texts::POINT_HIDDEN),
            (Moment::Unmeasured, texts::POINT_UNMEASURED),
            (Moment::Asleep, texts::POINT_ASLEEP),
        ] {
            let point = text(moment);
            assert_eq!((point.value.as_str(), point.note), (MISSING, note.en));
            assert!(point.apps.is_empty());
        }
        let hidden = text(Moment::Hidden);
        assert_eq!(hidden.value, "71 % CPU");
        assert_eq!(hidden.note, texts::POINT_HIDDEN.en);
    }

    #[test]
    fn a_point_names_the_apps_as_the_table_does() {
        let monitor = crate::monitor::tests::monitor_with_finder_names();
        let top = Top::read(GraphKind::Memory, &monitor);
        let expected = [("Buscar", 100.0), ("Buscar", 100.0), ("Calc", 100.0)];
        assert_eq!(names(&top), expected);
    }

    #[test]
    fn the_groups_of_this_mac_give_their_names() {
        let mut monitor = Monitor::new();
        monitor.refresh(GraphKind::Memory.needs().union(crate::monitor::Needs {
            memory: true,
            ..crate::monitor::Needs::NONE
        }));
        let top = Top::read(GraphKind::Memory, &monitor);
        let largest = monitor
            .groups()
            .filter_map(TrackedGroup::readable_memory)
            .max()
            .unwrap();
        let (name, figure) = top.apps().next().unwrap();
        assert_eq!(figure, largest as f32);
        assert!(
            monitor
                .groups()
                .any(|group| Rc::ptr_eq(&group.shown_name, name))
        );
    }
}
