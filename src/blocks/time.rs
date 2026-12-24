//! The current time.
//!
//! # Configuration
//!
//! Key        | Values | Default
//! -----------|--------|--------
//! `format`   | [MultiFormat][MaybeMultiFormatConfig] string. See [chrono docs](https://docs.rs/chrono/0.3.0/chrono/format/strftime/index.html#specifiers) for all options. | `[" $icon $timestamp.datetime() "]`
//! `interval` | Update interval in seconds | `10`
//! `timezone` | A timezone specifier (e.g. "Europe/Lisbon"), `"local"` for the system timezone, or a list of these to cycle through | `"local"`
//!
//! Placeholder   | Value                                       | Type     | Unit
//! --------------|---------------------------------------------|----------|-----
//! `icon`        | A static icon                               | Icon     | -
//! `timestamp`   | The current time                            | Datetime | -
//!
//! Action          | Default button
//! ----------------|---------------
//! `next_timezone` | Left
//! `prev_timezone` | Right
//! `next_format`   | -
//! `prev_format`   | -
//!
//! # Example
//!
//! ```toml
//! [[block]]
//! block = "time"
//! interval = 60
//! [block.format]
//! full = " $icon $timestamp.datetime(f:'%a %Y-%m-%d %R %Z', l:fr_BE) "
//! short = " $icon $timestamp.datetime(f:%R) "
//! ```
//!
//! Cycle between the system timezone and others by clicking:
//!
//! ```toml
//! [[block]]
//! block = "time"
//! timezone = ["local", "America/New_York", "Asia/Tokyo"]
//! format = " $icon $timestamp.datetime(f:'%a %d/%m %R %Z') "
//! ```
//!
//! # Non Gregorian calendars
//!
//! You can use calendars other than the Gregorian calendar by adding the calendar specifier in the locale string. When using
//! this feature you can't use chrono style format string, and you should use one of the options provided by
//! the `icu4x` crate: `short`, `medium`, `long`, `full`.
//! If you set `precision` to `hours`/`hour`/`h`, `minutes`/`minute`/`m`, or `seconds`/`second`/`s` then then the datetime will be formatted accordingly, otherwise only the date will be displayed.
//!
//! ** Only available using feature `icu_calendar`. **
//!
//! ## Example
//!
//! ```toml
//! [[block]]
//! block = "time"
//! interval = 60
//! format = "$timestamp.datetime(locale:'fa-IR-u-ca-persian', f:'full', precision: minutes)"
//! ```
//!
//! # Icons Used
//! - `time` (`$icon`)

use chrono::{Timelike as _, Utc};
use chrono_tz::Tz;

use super::prelude::*;

#[derive(Deserialize, Debug, SmartDefault)]
#[serde(default)]
pub struct Config {
    #[serde(flatten)]
    pub formats: MaybeMultiFormatConfig,
    #[default(10.into())]
    pub interval: Seconds,
    pub timezone: Option<Timezone>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
pub enum Timezone {
    Timezone(TimezoneSpec),
    Timezones(Vec<TimezoneSpec>),
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
pub enum TimezoneSpec {
    #[serde(rename = "local")]
    Local,
    #[serde(untagged)]
    Named(Tz),
}

impl TimezoneSpec {
    fn tz(self) -> Option<Tz> {
        match self {
            Self::Local => None,
            Self::Named(tz) => Some(tz),
        }
    }
}

pub(crate) fn prepare(config: &Config) -> Result<Arc<BlockPlan>> {
    let declare = |output: OutputPlan| output.icon("icon", IconChoices::one(icons::TIME));
    let formats = config
        .formats
        .with_default(" $icon $timestamp.datetime() ")?;
    BlockPlan::new(format_outputs(formats, declare))
}

pub(crate) async fn run(config: &Config, api: &CommonApi, plan: &Arc<BlockPlan>) -> Result<()> {
    let mut actions = api.get_actions()?;
    api.set_default_actions(&[
        (MouseButton::Left, None, "next_timezone"),
        (MouseButton::Right, None, "prev_timezone"),
    ])?;

    let mut formats = FormatRotation::new(plan)?;

    let timezones = match config.timezone.clone() {
        Some(tzs) => match tzs {
            Timezone::Timezone(tz) => vec![tz],
            Timezone::Timezones(tzs) => tzs,
        },
        None => Vec::new(),
    };

    let prev_step_length = timezones.len().saturating_sub(2);

    let mut timezone_iter = timezones.iter().cycle();

    let mut timezone = timezone_iter.next();

    let interval_seconds = config.interval.seconds().max(1);

    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(interval_seconds),
        Duration::from_secs(interval_seconds),
    );
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let output = formats.current();
        let mut widget = output.new_widget();
        let now = Utc::now();

        widget.set_values(map! {
            "icon" => Value::icon(icons::TIME),
            "timestamp" => Value::datetime(now, timezone.and_then(|tz| tz.tz()))
        });

        api.set_widget(widget)?;

        let phase = now.second() as u64 % interval_seconds;
        if phase != 0 {
            timer.reset_after(Duration::from_secs(interval_seconds - phase));
        }

        tokio::select! {
            _ = timer.tick() => (),
            _ = api.wait_for_update_request() => (),
            Some(action) = actions.recv() => match action.as_ref() {
                "next_timezone" => {
                    timezone = timezone_iter.next();
                },
                "prev_timezone" => {
                    timezone = timezone_iter.nth(prev_step_length);
                },
                "next_format" => {
                    formats.next();
                },
                "prev_format" => {
                   formats.prev();
                },
                _ => (),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(toml_str: &str) -> Config {
        toml::from_str(toml_str).unwrap()
    }

    #[test]
    fn timezone_list_accepts_local() {
        let config = config(r#"timezone = ["local", "Asia/Tokyo"]"#);
        let Some(Timezone::Timezones(timezones)) = config.timezone else {
            panic!("expected a list of timezones");
        };
        assert_eq!(
            timezones,
            [
                TimezoneSpec::Local,
                TimezoneSpec::Named(chrono_tz::Asia::Tokyo)
            ]
        );
    }

    #[test]
    fn single_timezone_accepts_local() {
        let config = config(r#"timezone = "local""#);
        assert!(matches!(
            config.timezone,
            Some(Timezone::Timezone(TimezoneSpec::Local))
        ));
    }

    #[test]
    fn unknown_timezone_is_rejected() {
        assert!(toml::from_str::<Config>(r#"timezone = ["Nowhere/Land"]"#).is_err());
    }

    #[test]
    fn plan_declares_single_output_with_time_icon() {
        let plan = prepare(&Config::default()).unwrap();
        let ids: Vec<_> = plan.outputs().map(|o| o.id()).collect();
        assert_eq!(ids, ["format"]);
        let main = plan.output("format").unwrap();
        assert_eq!(main.single_icon("icon").unwrap(), "time");
        assert!(main.format().contains_key("timestamp"));
    }

    #[test]
    fn plan_uses_configured_format() {
        let plan = prepare(&config(r#"format = " $timestamp.datetime(f:%R) ""#)).unwrap();
        let main = plan.output("format").unwrap();
        assert!(main.format().contains_key("timestamp"));
        assert!(!main.format().contains_key("icon"));
    }

    #[test]
    fn every_configured_format_gets_an_output() {
        let plan = prepare(&config(
            r#"format = [" $icon ", " $icon $timestamp.datetime(f:%R) "]"#,
        ))
        .unwrap();
        let ids: Vec<_> = plan.outputs().map(|o| o.id()).collect();
        assert_eq!(ids, ["format", "format2"]);
        let second = plan.output("format2").unwrap();
        assert!(second.format().contains_key("timestamp"));
        assert_eq!(second.single_icon("icon").unwrap(), "time");
    }
}
