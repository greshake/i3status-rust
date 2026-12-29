use std::iter::repeat_n;
use std::time::Instant;

use crate::escape::CollectEscaped as _;

use super::*;

const DEFAULT_STR_MIN_WIDTH: usize = 0;
const DEFAULT_STR_MAX_WIDTH: usize = usize::MAX;
const DEFAULT_STR_ROT_INTERVAL: Option<f64> = None;
const DEFAULT_STR_ROT_SEP: Option<String> = None;

pub const DEFAULT_STRING_FORMATTER: StrFormatter = StrFormatter {
    min_width: DEFAULT_STR_MIN_WIDTH,
    max_width: DEFAULT_STR_MAX_WIDTH,
    rot_interval_ms: None,
    init_time: None,
    rot_separator: None,
    case: None,
};

#[derive(Debug)]
enum TextCase {
    Upper,
    Lower,
}

#[derive(Debug)]
pub struct StrFormatter {
    min_width: usize,
    max_width: usize,
    rot_interval_ms: Option<u64>,
    init_time: Option<Instant>,
    rot_separator: Option<String>,
    case: Option<TextCase>,
}

impl StrFormatter {
    pub(super) fn from_args(args: &[Arg]) -> Result<Self> {
        let mut min_width = DEFAULT_STR_MIN_WIDTH;
        let mut max_width = DEFAULT_STR_MAX_WIDTH;
        let mut rot_interval = DEFAULT_STR_ROT_INTERVAL;
        let mut rot_separator = DEFAULT_STR_ROT_SEP;
        let mut case = None;
        for arg in args {
            match arg.key {
                "min_width" | "min_w" => {
                    min_width = arg.parse_value()?;
                }
                "max_width" | "max_w" => {
                    max_width = arg.parse_value()?;
                }
                "width" | "w" => {
                    min_width = arg.parse_value()?;
                    max_width = min_width;
                }
                "rot_interval" => {
                    rot_interval = Some(arg.parse_value()?);
                }
                "rot_separator" => {
                    rot_separator = Some(arg.parse_value()?);
                }
                "case" => {
                    case = Some(match arg.val {
                        Some("upper") => TextCase::Upper,
                        Some("lower") => TextCase::Lower,
                        _ => return Err(Error::new("Expected 'upper' or 'lower' for 'case'")),
                    });
                }
                other => {
                    return Err(Error::new(format!("Unknown argument for 'str': '{other}'")));
                }
            }
        }
        if max_width < min_width {
            return Err(Error::new(
                "Max width must be greater of equal to min width",
            ));
        }
        if let Some(rot_interval) = rot_interval
            && rot_interval < 0.1
        {
            return Err(Error::new("Interval must be greater than 0.1"));
        }
        Ok(StrFormatter {
            min_width,
            max_width,
            rot_interval_ms: rot_interval.map(|x| (x * 1e3) as u64),
            init_time: Some(Instant::now()),
            rot_separator,
            case,
        })
    }
}

impl Formatter for StrFormatter {
    fn format(&self, val: &Value, config: &SharedConfig) -> Result<String, FormatError> {
        match val {
            Value::Text(text) => {
                let text = match self.case {
                    Some(TextCase::Upper) => Cow::Owned(text.to_uppercase()),
                    Some(TextCase::Lower) => Cow::Owned(text.to_lowercase()),
                    None => Cow::Borrowed(text.as_str()),
                };
                let text: Vec<&str> = text.graphemes(true).collect();
                let width = text.len();
                Ok(match (self.rot_interval_ms, self.init_time) {
                    (Some(rot_interval_ms), Some(init_time)) if width > self.max_width => {
                        let rot_separator: Vec<&str> = self
                            .rot_separator
                            .as_deref()
                            .unwrap_or("|")
                            .graphemes(true)
                            .collect();
                        let width = width + rot_separator.len(); // Now we include `rot_separator` at the end
                        let step = (init_time.elapsed().as_millis() as u64 / rot_interval_ms)
                            as usize
                            % width;
                        let w1 = self.max_width.min(width - step);
                        text.iter()
                            .chain(rot_separator.iter())
                            .skip(step)
                            .take(w1)
                            .chain(text.iter())
                            .take(self.max_width)
                            .collect_pango_escaped()
                    }
                    _ => text
                        .iter()
                        .chain(repeat_n(&" ", self.min_width.saturating_sub(width)))
                        .take(self.max_width)
                        .collect_pango_escaped(),
                })
            }
            Value::Icon(icon, value) => config.get_icon(icon, *value).map_err(Into::into),
            other => Err(FormatError::IncompatibleFormatter {
                ty: other.type_name(),
                fmt: "str",
            }),
        }
    }

    fn interval(&self) -> Option<Duration> {
        self.rot_interval_ms.map(Duration::from_millis)
    }
}

#[cfg(test)]
mod tests {
    use crate::config::SharedConfig;
    use crate::formatting::{Format, Values, value::Value};

    fn render(template: &str, text: &str) -> String {
        let format = template.parse::<Format>().unwrap();
        let values = Values::from([("title".into(), Value::text(text.into()))]);
        let (full, _) = format.render(&values, &SharedConfig::default()).unwrap();
        full.into_iter().map(|part| part.text).collect()
    }

    #[test]
    fn text_case() {
        assert_eq!(render("$title.str()", "MiXeD"), "MiXeD");
        assert_eq!(render("$title.str(case:lower)", "CAFÉ"), "café");
        assert_eq!(
            render("$title.str(case:upper)", "a & <b>"),
            "A &amp; &lt;B&gt;"
        );
    }

    #[test]
    fn case_conversion_precedes_width_and_rotation() {
        assert_eq!(render("$title.str(case:upper,max_w:3)", "Maß"), "MAS");
        assert_eq!(render("$title.str(case:upper,min_w:5)", "Maß"), "MASS ");
        assert_eq!(
            render("$title.str(case:lower,w:1,rot_interval:60)", "İX"),
            "i\u{307}"
        );
    }

    #[test]
    fn invalid_case_is_rejected() {
        assert!("$title.str(case:invalid)".parse::<Format>().is_err());
        assert!("$title.str(case)".parse::<Format>().is_err());
    }
}
