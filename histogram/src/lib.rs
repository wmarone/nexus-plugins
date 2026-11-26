//! `histogram`: one series over time, as bars or a smoothed area. The newest
//! sample is at the right edge.

use std::f64::consts::PI;

use nexus_plugin_common::{
    Color, Error, Frame, HostHandle, InstanceConfig, Plugin, PluginKind, Rect, Result, SeriesDesc,
    Surface, Values, export_plugin, parse_config,
};
use serde::Deserialize;

const DEFAULT_BAR_WIDTH: u32 = 4;
const DEFAULT_GAP: u32 = 2;
const DEFAULT_STEP: u32 = 8;
/// Opacity of the area under a smooth line.
const FILL_ALPHA: u8 = 110;

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
enum Style {
    #[default]
    Bars,
    Smooth,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Settings {
    style: Style,
    color: Option<Color>,
    /// Bars only.
    bar_width: Option<u32>,
    /// Bars only: pixels between bars.
    gap: Option<u32>,
    /// Smooth only: pixels between samples.
    step: Option<u32>,
    /// Override the bottom and top of the scale.
    min: Option<f64>,
    max: Option<f64>,
}

/// The settings that apply to one style, checked.
#[derive(Debug, Clone, Copy)]
enum Shape {
    Bars { width: u32, gap: u32 },
    Smooth { step: u32 },
}

impl Shape {
    fn new(s: &Settings, area: u32) -> Result<Shape> {
        let within = |key: &str, v: u32, lo: u32| {
            if (lo..=area).contains(&v) {
                Ok(v)
            } else {
                Err(Error(format!("config: {key} {v} is outside {lo}..={area}")))
            }
        };
        let unused = |key: &str, set: bool, style: &str| {
            if set {
                Err(Error(format!(
                    "config: '{key}' does not apply to style '{style}'"
                )))
            } else {
                Ok(())
            }
        };
        match s.style {
            Style::Bars => {
                unused("step", s.step.is_some(), "bars")?;
                Ok(Shape::Bars {
                    width: within("bar-width", s.bar_width.unwrap_or(DEFAULT_BAR_WIDTH), 1)?,
                    gap: within("gap", s.gap.unwrap_or(DEFAULT_GAP), 0)?,
                })
            }
            Style::Smooth => {
                unused("bar-width", s.bar_width.is_some(), "smooth")?;
                unused("gap", s.gap.is_some(), "smooth")?;
                Ok(Shape::Smooth {
                    step: within("step", s.step.unwrap_or(DEFAULT_STEP), 1)?,
                })
            }
        }
    }

    /// How many of the newest samples can show in `area` pixels.
    fn visible(self, area: u32) -> usize {
        (match self {
            Shape::Bars { width, gap } => (area - width) / (width + gap) + 1,
            // One more than fits, for the partial segment at the left edge.
            Shape::Smooth { step } => (area - 1).div_ceil(step) + 1,
        }) as usize
    }
}

/// The values at the bottom and top of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scale {
    lo: f64,
    hi: f64,
}

impl Scale {
    /// Each end comes from the config, else the series description, else the
    /// visible data (with zero as the bottom unless the data goes below it).
    fn new(
        cfg: (Option<f64>, Option<f64>),
        series: (Option<f64>, Option<f64>),
        data: &[f64],
    ) -> Scale {
        let finite = || data.iter().copied().filter(|v| v.is_finite());
        let pick = |a: Option<f64>, b: Option<f64>| a.or(b.filter(|v| v.is_finite()));
        let lo = pick(cfg.0, series.0).unwrap_or_else(|| finite().fold(0.0, f64::min));
        let mut hi = pick(cfg.1, series.1).unwrap_or_else(|| finite().fold(lo, f64::max));
        if hi <= lo {
            hi = lo + lo.abs().max(1.0);
        }
        Scale { lo, hi }
    }

    /// Column height in pixels for `v`, 1..=`height`. Values off the scale are
    /// clamped; a value that is not a number draws nothing.
    fn height(self, v: f64, height: u32) -> Option<u32> {
        v.is_finite().then(|| {
            let fraction = ((v - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0);
            ((fraction * height as f64).round() as u32).clamp(1, height)
        })
    }
}

pub struct Histogram {
    settings: Settings,
    shape: Shape,
    series: Option<SeriesDesc>,
    surface: Surface,
}

impl Histogram {
    /// `data` holds the visible samples, newest first.
    fn draw(&mut self, data: &[f64], scale: Scale) {
        let color = self.settings.color.unwrap_or(Color::new(64, 200, 96)).0;
        let (w, h) = (self.surface.width(), self.surface.height());
        match self.shape {
            Shape::Bars { width, gap } => {
                for (age, &v) in data.iter().enumerate() {
                    let Some(bar) = scale.height(v, h) else {
                        continue;
                    };
                    let x = w - width - age as u32 * (width + gap);
                    self.surface.fill(
                        Rect {
                            x,
                            y: h - bar,
                            width,
                            height: bar,
                        },
                        color,
                    );
                }
            }
            Shape::Smooth { step } => {
                // Top row of the column to the right, to join the line up.
                let mut previous: Option<u32> = None;
                for from_right in 0..w {
                    let age = (from_right / step) as usize;
                    let t = (from_right % step) as f64 / step as f64;
                    let value = match (data.get(age), data.get(age + 1)) {
                        (Some(&v), _) if t == 0.0 => Some(v),
                        (Some(&newer), Some(&older)) => {
                            let t = (1.0 - (t * PI).cos()) / 2.0; // cosine interpolation
                            Some(newer * (1.0 - t) + older * t)
                        }
                        _ => None,
                    };
                    let Some(column) = value.and_then(|v| scale.height(v, h)) else {
                        previous = None;
                        continue;
                    };
                    let x = w - 1 - from_right;
                    let top = h - column;
                    // The line covers this column's top and reaches toward its
                    // neighbor's, so steep slopes have no holes.
                    let (first, last) = match previous {
                        Some(p) if p > top => (top, p - 1),
                        Some(p) if p < top => (p + 1, top),
                        _ => (top, top),
                    };
                    for y in top..h {
                        self.surface.set_alpha(x, y, color, FILL_ALPHA);
                    }
                    for y in first..=last {
                        self.surface.set(x, y, color);
                    }
                    previous = Some(top);
                }
            }
        }
    }
}

impl Plugin for Histogram {
    const NAME: &'static str = "histogram";
    const KIND: PluginKind = PluginKind::VISUAL;
    const DEFAULT_CONFIG: &'static str = "\
# bars or smooth
style: bars
color: \"#40c860\"
# bars only, in pixels
bar-width: 4
gap: 2
# smooth only, pixels between samples
# step: 8
# Fix the ends of the scale. By default the series' own limits are used, and
# where it has none, the scale follows the data.
# min: 0
# max: 100
";

    fn init(_: HostHandle) -> Result<Self> {
        Ok(Histogram {
            settings: Settings::default(),
            shape: Shape::Bars {
                width: DEFAULT_BAR_WIDTH,
                gap: DEFAULT_GAP,
            },
            series: None,
            surface: Surface::default(),
        })
    }

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()> {
        config.check_size(nexus_plugin_common::MIN_WIDTH)?;
        let settings: Settings = parse_config(config.yaml)?;
        let [series] = config.series.as_slice() else {
            return Err(Error(format!(
                "histogram draws exactly one series, but 'source' selects {}; name one, as in 'cpu.total'",
                config.series.len()
            )));
        };
        if [settings.min, settings.max]
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
        {
            return Err(Error::new("config: min and max must be finite numbers"));
        }
        if let (Some(lo), Some(hi)) = (settings.min, settings.max)
            && lo >= hi
        {
            return Err(Error(format!(
                "config: min {lo} must be less than max {hi}"
            )));
        }
        self.shape = Shape::new(&settings, config.width)?;
        self.settings = settings;
        self.series = Some(series.clone());
        self.surface = Surface::new(config.width, config.height);
        Ok(())
    }

    fn render(&mut self, series: &[Values<'_>]) -> Result<Frame<'_>> {
        let desc = self
            .series
            .as_ref()
            .ok_or_else(|| Error::new("render before set_config"))?;
        let [values] = series else {
            return Err(Error(format!("expected one series, got {}", series.len())));
        };
        let data: Vec<f64> = (0..self.shape.visible(self.surface.width()))
            .map_while(|age| values.newest(age))
            .collect();
        let scale = Scale::new(
            (self.settings.min, self.settings.max),
            (desc.min, desc.max),
            &data,
        );
        self.surface.clear();
        self.draw(&data, scale);
        Ok(Frame {
            pixels: self.surface.pixels(),
            next_render_ms: 0,
        })
    }
}

export_plugin!(Histogram);

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_plugin_common::testing::{Harness, Picture, TestSeries};

    /// Render `values` on a 0..=10 scale into a 20 x 10 area.
    fn picture(yaml: &str, values: &[f64]) -> Picture {
        let series = [TestSeries {
            min: Some(0.0),
            max: Some(10.0),
            ..TestSeries::new(values)
        }];
        let mut h = Harness::<Histogram>::started(yaml, 20, 10, &series);
        h.render(&series).unwrap()
    }

    /// Lit pixels in each column.
    fn columns(p: &Picture) -> Vec<usize> {
        (0..p.width)
            .map(|x| (0..10).filter(|&y| p.pixel(x, y)[3] != 0).count())
            .collect()
    }

    #[test]
    fn default_config_is_accepted() {
        Harness::<Histogram>::started(Histogram::DEFAULT_CONFIG, 320, 48, &[TestSeries::new(&[])]);
    }

    #[test]
    fn needs_exactly_one_series() {
        for n in [0, 2] {
            let series: Vec<_> = (0..n).map(|_| TestSeries::new(&[])).collect();
            let e = Harness::<Histogram>::new()
                .set_config("", 100, 48, &series)
                .unwrap_err();
            assert!(e.contains("exactly one series"), "{e}");
        }
    }

    #[test]
    fn bad_configs_are_rejected() {
        let cases = [
            ("style: pie", "unknown variant `pie`"),
            ("bogus: 1", "unknown field `bogus`"),
            ("bar-width: 0", "bar-width 0"),
            ("bar-width: 101", "bar-width 101"),
            ("step: 4", "does not apply"),
            ("style: smooth\ngap: 1", "does not apply"),
            ("style: smooth\nstep: 0", "step 0"),
            ("min: 5\nmax: 5", "must be less than"),
            ("max: .nan", "finite"),
        ];
        for (yaml, want) in cases {
            let e = Harness::<Histogram>::new()
                .set_config(yaml, 100, 48, &[TestSeries::new(&[])])
                .unwrap_err();
            assert!(e.contains(want), "{yaml:?}: {e}");
        }
    }

    #[test]
    fn nothing_polled_yet_is_transparent() {
        for style in ["style: bars", "style: smooth"] {
            assert!(picture(style, &[]).pixels.iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn bars_start_at_the_right_edge() {
        // Two samples, 4 px wide with 2 px gaps: x 10..14 and 16..20.
        let c = columns(&picture("", &[5.0, 10.0]));
        assert_eq!(c[..10], [0; 10]);
        assert_eq!(c[10..], [5, 5, 5, 5, 0, 0, 10, 10, 10, 10]);
    }

    #[test]
    fn only_the_newest_samples_show() {
        let mut values = vec![10.0; 50];
        values.extend([2.0; 4]);
        let c = columns(&picture("bar-width: 5\ngap: 0", &values));
        assert_eq!(c, [2; 20]);
    }

    #[test]
    fn values_off_the_scale_are_clamped_and_nan_is_skipped() {
        let c = columns(&picture(
            "bar-width: 5\ngap: 0",
            &[-3.0, f64::NAN, 99.0, 0.0],
        ));
        assert_eq!(c, [[1; 5], [0; 5], [10; 5], [1; 5]].concat());
    }

    #[test]
    fn config_limits_override_the_series() {
        let c = columns(&picture("bar-width: 20\nmax: 20", &[10.0]));
        assert_eq!(c, [5; 20]);
    }

    #[test]
    fn scale_follows_data_without_limits() {
        let none = (None, None);
        assert_eq!(
            Scale::new(none, none, &[2.0, 8.0]),
            Scale { lo: 0.0, hi: 8.0 }
        );
        assert_eq!(
            Scale::new(none, none, &[-4.0, 4.0]),
            Scale { lo: -4.0, hi: 4.0 }
        );
        assert_eq!(
            Scale::new(none, none, &[0.0, 0.0]),
            Scale { lo: 0.0, hi: 1.0 }
        );
        assert_eq!(
            Scale::new(none, none, &[f64::INFINITY]),
            Scale { lo: 0.0, hi: 1.0 }
        );
        assert_eq!(
            Scale::new(none, (Some(50.0), None), &[10.0]),
            Scale {
                lo: 50.0,
                hi: 100.0
            }
        );
    }

    #[test]
    fn smooth_covers_only_the_span_of_its_samples() {
        let c = columns(&picture("style: smooth\nstep: 5", &[0.0, 10.0, 5.0]));
        assert!(c[..9].iter().all(|&n| n == 0), "{c:?}");
        assert!(c[9..].iter().all(|&n| n > 0), "{c:?}");
        assert_eq!((c[19], c[14], c[9]), (5, 10, 1));
    }

    #[test]
    fn smooth_line_is_opaque_over_a_translucent_fill() {
        let p = picture("style: smooth\ncolor: '#ffffff'", &[8.0; 4]);
        assert_eq!(p.pixel(19, 2), [255; 4]);
        assert_eq!(p.pixel(19, 5), [FILL_ALPHA; 4]);
        assert_eq!(p.pixel(19, 1), [0; 4]);
    }

    #[test]
    fn every_width_and_style_stays_in_bounds() {
        let values: Vec<f64> = (0..700).map(|i| (i % 13) as f64).collect();
        for width in [10, 11, 319, 640] {
            for yaml in [
                "",
                "bar-width: 1\ngap: 0",
                "style: smooth\nstep: 1",
                "style: smooth\nstep: 7",
            ] {
                let series = [TestSeries::new(&values)];
                Harness::<Histogram>::started(yaml, width, 48, &series)
                    .render(&series)
                    .unwrap();
            }
        }
    }
}
