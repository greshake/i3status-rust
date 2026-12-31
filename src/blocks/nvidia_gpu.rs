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
//! Requires NVML for displaying info and `nvidia_settings` for setting fan speed.
//!
//! On laptops with switchable graphics, this block powers on the dedicated GPU every time it
//! updates, which keeps the GPU awake and raises power consumption. Increase `interval` or avoid this
//! block if that matters on battery.
//!
//! # Configuration
//!
//! Key | Values | Default
//! ----|--------|--------
//! `gpu_id` | GPU id in system. | `0`
//! `format` | A string to customise the output of this block. See below for available placeholders. | `" $icon $utilization $vram_used $temperature "`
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

use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::{Device, Nvml};
use tokio::process::Command;

const MEM_BTN: &str = "mem_btn";
const FAN_BTN: &str = "fan_btn";

use super::prelude::*;
use crate::formatting::Format;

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
                .with_default(" $icon $utilization $vram_used $temperature ")?,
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

    let nvml = Nvml::init().error("Failed to load NVML")?;
    let gpu = nvml
        .device_by_index(config.gpu_id as u32)
        .error("Failed to find GPU")?;
    let mut timer = config.interval.timer();

    // Read the initial info
    let mut info = read_info(&gpu, output_main.format())?;
    let mut show_mem_total = false;
    let mut fan_controlled = false;

    loop {
        let mut widget = output_main.new_widget();

        widget.state = match info.temperature {
            t if t <= config.idle => State::Idle,
            t if t <= config.good => State::Good,
            t if t <= config.info => State::Info,
            t if t <= config.warning => State::Warning,
            _ => State::Critical,
        };

        widget.set_values(map! {
            "icon" => Value::icon(icons::GPU),
            "name" => Value::text(info.name.clone()),
            "utilization" => Value::percents(info.utilization),
            "memory" => Value::bytes(if show_mem_total {info.mem_total} else {info.mem_used}).with_instance(MEM_BTN),
            "vram_total" => Value::bytes(info.mem_total),
            "vram_used" => Value::bytes(info.mem_used),
            "vram_used_percents" => Value::percents(info.mem_used / info.mem_total * 100.0),
            "temperature" => Value::degrees_c(info.temperature),
            "fan_speed" => Value::percents(info.fan_speed).with_instance(FAN_BTN).underline(fan_controlled).italic(fan_controlled),
            "clocks" => Value::hertz(info.clocks),
            "power" => Value::watts(info.power_draw),
        });

        api.set_widget(widget)?;

        select! {
            _ = timer.tick() => info = read_info(&gpu, output_main.format())?,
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

#[derive(Debug, Default)]
struct GpuInfo {
    name: String,
    mem_total: f64,   // bytes
    mem_used: f64,    // bytes
    utilization: f64, // percents
    temperature: u32, // degrees
    fan_speed: u32,   // percents
    clocks: f64,      // hertz
    power_draw: f64,  // watts
}

fn read_info(gpu: &Device, format: &Format) -> Result<GpuInfo> {
    let memory = gpu.memory_info().error("Failed to read GPU memory")?;
    let mut info = GpuInfo {
        name: gpu.name().unwrap_or_default(),
        mem_total: memory.total as f64,
        mem_used: memory.used as f64,
        temperature: gpu.temperature(TemperatureSensor::Gpu).unwrap_or_default(),
        // Used by the fan actions, even if not in `format`
        fan_speed: gpu.fan_speed(0).unwrap_or_default(),
        ..GpuInfo::default()
    };
    // These calls are slow and block other programs, so skip unused ones
    if format.contains_key("utilization") {
        info.utilization = gpu.utilization_rates().map_or(0.0, |u| u.gpu.into());
    }
    if format.contains_key("clocks") {
        info.clocks = gpu.clock_info(Clock::Graphics).unwrap_or_default() as f64 * 1e6;
    }
    if format.contains_key("power") {
        info.power_draw = gpu.power_usage().unwrap_or_default() as f64 / 1e3;
    }
    Ok(info)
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
}
