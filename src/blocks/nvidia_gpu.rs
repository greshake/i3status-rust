//! Display the stats of your NVidia GPU
//!
//! By default `show_temperature` shows the used memory. Clicking the left mouse on the
//! "temperature" part of the block will alternate it between showing used or total available
//! memory.
//!
//! Clicking the left mouse button on the "fan speed" part of the block will cause it to enter into
//! a fan speed setting mode. In this mode you can scroll the mouse wheel over the block to change
//! the fan speeds, and left click to exit the mode.
//!
//! Requires `nvidia-smi` for displaying info and `nvidia_settings` for setting fan speed.
//!
//! On laptops with switchable graphics, `nvidia-smi` powers on the dedicated GPU every time it
//! runs, which keeps the GPU awake and raises power consumption. Increase `interval` or avoid this
//! block if that matters on battery.
//!
//! # Configuration
//!
//! Key | Values | Default
//! ----|--------|--------
//! `gpu_id` | GPU id in system. | `0`
//! `format` | A string to customise the output of this block. See below for available placeholders. | `" $icon $utilization $vram_used{ $temperature\|} "`
//! `interval` | Update interval in seconds. | `1`
//! `idle` | Maximum temperature, below which state is set to idle | `50`
//! `good` | Maximum temperature, below which state is set to good | `70`
//! `info` | Maximum temperature, below which state is set to info | `75`
//! `warning` | Maximum temperature, below which state is set to warning | `80`
//!
//! Placeholder   | Type   | Unit
//! --------------|--------|---------------
//! `icon`        | Icon   | -
//! `name`        | Text   | -
//! `utilization` | Number | Percents
//! `memory`      | Number *DEPRECATED* | Bytes
//! `vram_total`  | Number | Bytes
//! `vram_used`   | Number | Bytes
//! `vram_used_percents` | Number | Percents
//! `temperature` | Number | Degrees
//! `fan_speed`   | Number | Percents
//! `clocks`      | Number | Hertz
//! `power`       | Number | Watts
//!
//! `temperature` is absent if the GPU does not report it.
//!
//! `memory` has been deprecated in favor of `vram_used` and `vram_total`.
//!
//! Widget    | Placeholder
//! ----------|-------------
//! `mem_btn` | `$memory`
//! `fan_btn` | `$fan_speed`
//!
//! Action                  | Default button
//! ------------------------|----------------
//! `toggle_mem_total` *DEPRECATED* | Left on `mem_btn`
//! `toggle_fan_controlled` | Left on `fan_btn`
//! `fan_speed_up`          | Wheel Up on `fan_btn`
//! `fan_speed_down`        | Wheel Down on `fan_btn`
//!
//! # Example
//!
//! ```toml
//! [[block]]
//! block = "nvidia_gpu"
//! interval = 1
//! format = " $icon GT 1030 $utilization $temperature $clocks "
//! ```
//!
//! # Icons Used
//! - `gpu` (`$icon`)
//!
//! # TODO
//! - Provide a `mappings` option similar to `keyboard_layout`'s  to map GPU names to labels?

use std::process::Stdio;
use std::str::FromStr;

use tokio::io::{BufReader, Lines};
use tokio::process::Command;

const MEM_BTN: &str = "mem_btn";
const FAN_BTN: &str = "fan_btn";
const QUERY: &str = "--query-gpu=name,memory.total,utilization.gpu,memory.used,temperature.gpu,fan.speed,clocks.current.graphics,power.draw,";
const FORMAT: &str = "--format=csv,noheader,nounits";

use super::prelude::*;

#[derive(Deserialize, Debug, SmartDefault)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub format: FormatConfig,
    #[default(1.into())]
    pub interval: Seconds,
    #[default(0)]
    pub gpu_id: u64,
    #[default(50)]
    pub idle: u32,
    #[default(70)]
    pub good: u32,
    #[default(75)]
    pub info: u32,
    #[default(80)]
    pub warning: u32,
}

pub(crate) fn prepare(config: &Config) -> Result<Arc<BlockPlan>> {
    BlockPlan::new(vec![
        OutputPlan::new(
            "main",
            config
                .format
                .with_default(" $icon $utilization $vram_used{ $temperature|} ")?,
        )
        .icon("icon", IconChoices::one(icons::GPU)),
    ])
}

pub(crate) async fn run(config: &Config, api: &CommonApi, plan: &Arc<BlockPlan>) -> Result<()> {
    let mut actions = api.get_actions()?;
    api.set_default_actions(&[
        (MouseButton::Left, Some(MEM_BTN), "toggle_mem_total"),
        (MouseButton::Left, Some(FAN_BTN), "toggle_fan_controlled"),
        (MouseButton::WheelUp, Some(FAN_BTN), "fan_speed_up"),
        (MouseButton::WheelDown, Some(FAN_BTN), "fan_speed_down"),
    ])?;

    let output_main = plan.output("main")?;

    // Run `nvidia-smi` command
    let mut child = Command::new("nvidia-smi")
        .args([
            "-l",
            &config.interval.seconds().to_string(),
            "-i",
            &config.gpu_id.to_string(),
            QUERY,
            FORMAT,
        ])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .error("Failed to execute nvidia-smi")?;
    let mut reader = BufReader::new(child.stdout.take().unwrap()).lines();

    // Read the initial info
    let mut info = GpuInfo::from_reader(&mut reader).await?;
    let mut show_mem_total = false;
    let mut fan_controlled = false;

    loop {
        let mut widget = output_main.new_widget();

        widget.state = match info.temperature {
            None => State::Idle,
            Some(t) if t <= config.idle.into() => State::Idle,
            Some(t) if t <= config.good.into() => State::Good,
            Some(t) if t <= config.info.into() => State::Info,
            Some(t) if t <= config.warning.into() => State::Warning,
            Some(_) => State::Critical,
        };

        widget.set_values(map! {
            "icon" => Value::icon(icons::GPU),
            "name" => Value::text(info.name.clone()),
            "utilization" => Value::percents(info.utilization),
            "memory" => Value::bytes(if show_mem_total {info.mem_total} else {info.mem_used}).with_instance(MEM_BTN),
            "vram_total" => Value::bytes(info.mem_total),
            "vram_used" => Value::bytes(info.mem_used),
            "vram_used_percents" => Value::percents(info.mem_used / info.mem_total * 100.0),
            [if let Some(t) = info.temperature] "temperature" => Value::degrees_c(t),
            "fan_speed" => Value::percents(info.fan_speed).with_instance(FAN_BTN).underline(fan_controlled).italic(fan_controlled),
            "clocks" => Value::hertz(info.clocks),
            "power" => Value::watts(info.power_draw),
        });

        api.set_widget(widget)?;

        select! {
            new_info = GpuInfo::from_reader(&mut reader) => {
                info = new_info?;
            }
            code = child.wait() => {
                let code = code.error("failed to check nvidia-smi exit code")?;
                return Err(Error::new(format!("nvidia-smi exited with code {code}")));
            }
            Some(action) = actions.recv() => match action.as_ref() {
                "toggle_mem_total" => {
                    show_mem_total = !show_mem_total;
                }
                "toggle_fan_controlled" => {
                    fan_controlled = !fan_controlled;
                    set_fan_speed(config.gpu_id, fan_controlled.then_some(info.fan_speed)).await?;
                }
                "fan_speed_up" if fan_controlled && info.fan_speed < 100 => {
                    info.fan_speed += 1;
                    set_fan_speed(config.gpu_id, Some(info.fan_speed)).await?;
                }
                "fan_speed_down" if fan_controlled && info.fan_speed > 0 => {
                    info.fan_speed -= 1;
                    set_fan_speed(config.gpu_id, Some(info.fan_speed)).await?;
                }
                _ => (),
            }
        }
    }
}

#[derive(Debug)]
struct GpuInfo {
    name: String,
    mem_total: f64,           // bytes
    mem_used: f64,            // bytes
    utilization: f64,         // percents
    temperature: Option<f64>, // degrees
    fan_speed: u32,           // percents
    clocks: f64,              // hertz
    power_draw: f64,          // watts
}

impl GpuInfo {
    /// Read a line from provided reader and parse it
    ///
    /// # Cancel safety
    ///
    /// This method should be cancellation safe, because it has only one `.await` and it is on `next_line`, which is cancellation safe.
    async fn from_reader<B: AsyncBufRead + Unpin>(reader: &mut Lines<B>) -> Result<Self> {
        const ERR_MSG: &str = "failed to read from nvidia-smi";
        reader
            .next_line()
            .await
            .error(ERR_MSG)?
            .error(ERR_MSG)?
            .parse::<GpuInfo>()
            .error("failed to parse nvidia-smi output")
    }
}

impl FromStr for GpuInfo {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.trim().split(", ");
        let mut next = |property: &str| {
            parts
                .next()
                .or_error(|| format!("missing property: {property}"))
        };
        let number = |s: &str| s.parse::<f64>().ok();

        // `memory` and `clocks` are initially in MiB and MHz, parse them accordingly
        Ok(GpuInfo {
            name: next("name")?.to_string(),
            mem_total: number(next("mem_total")?).unwrap_or_default() * 1024.0 * 1024.0,
            utilization: number(next("utilization")?).unwrap_or_default(),
            mem_used: number(next("mem_used")?).unwrap_or_default() * 1024.0 * 1024.0,
            // Some drivers report decimals, such as "49.28"
            temperature: number(next("temperature")?),
            fan_speed: number(next("fan_speed")?).unwrap_or_default().round() as u32,
            clocks: number(next("clocks")?).unwrap_or_default() * 1e6,
            power_draw: number(next("power_draw")?).unwrap_or_default(),
        })
    }
}

async fn set_fan_speed(id: u64, speed: Option<u32>) -> Result<()> {
    const ERR_MSG: &str = "Failed to execute nvidia-settings";
    let mut cmd = Command::new("nvidia-settings");
    if let Some(speed) = speed {
        cmd.args([
            "-a",
            &format!("[gpu:{id}]/GPUFanControlState=1"),
            "-a",
            &format!("[fan:{id}]/GPUTargetFanSpeed={speed}"),
        ]);
    } else {
        cmd.args(["-a", &format!("[gpu:{id}]/GPUFanControlState=0")]);
    }
    if cmd
        .spawn()
        .error(ERR_MSG)?
        .wait()
        .await
        .error(ERR_MSG)?
        .success()
    {
        Ok(())
    } else {
        Err(Error::new(ERR_MSG))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_declares_single_output_with_gpu_icon() {
        let plan = prepare(&Config::default()).unwrap();
        let ids: Vec<_> = plan.outputs().map(|o| o.id()).collect();
        assert_eq!(ids, ["main"]);
        let main = plan.output("main").unwrap();
        assert_eq!(main.single_icon("icon").unwrap(), "gpu");
        assert!(main.format().contains_key("utilization"));
    }

    #[test]
    fn plan_uses_configured_format() {
        let config = Config {
            format: " $icon $fan_speed ".parse().unwrap(),
            ..Config::default()
        };
        let plan = prepare(&config).unwrap();
        let main = plan.output("main").unwrap();
        assert!(main.format().contains_key("fan_speed"));
        assert!(!main.format().contains_key("utilization"));
    }

    #[test]
    fn parses_decimal_temperature_and_unavailable_fan() {
        let info: GpuInfo = "NVIDIA GeForce GTX 1660 Ti, 6144, 0, 6, 49.28, [N/A], 300, 3.26"
            .parse()
            .unwrap();
        assert_eq!(info.temperature, Some(49.28));
        assert_eq!(info.fan_speed, 0);
        assert_eq!(info.clocks, 300e6);
    }

    #[test]
    fn parses_integer_temperature_and_fan_speed() {
        let info: GpuInfo = "GeForce GT 1030, 2048, 12, 512, 49, 35, 1200, 20.5"
            .parse()
            .unwrap();
        assert_eq!(info.temperature, Some(49.0));
        assert_eq!(info.fan_speed, 35);
    }

    #[test]
    fn unavailable_temperature_is_not_zero() {
        let info: GpuInfo = "GPU, 2048, 12, 512, [N/A], 35, 1200, 20.5".parse().unwrap();
        assert_eq!(info.temperature, None);
    }

    #[test]
    fn missing_property_is_an_error() {
        assert!("GPU, 2048, 12".parse::<GpuInfo>().is_err());
    }
}
