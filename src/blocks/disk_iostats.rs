//! Disk I/O statistics
//!
//! # Configuration
//!
//! Key | Values | Default
//! ----|--------|--------
//! `device` | Block device or partition name to monitor (as specified in `/dev/`) | If not set, device will be automatically selected every `interval`
//! `format` | A string to customise the output of this block. See below for available placeholders. | `" $icon $speed_read.eng(prefix:K) $speed_write.eng(prefix:K) "`
//! `interval` | Update interval in seconds | `2`
//! `missing_format` | Same as `format` but for when the device is missing | `" × "`
//!
//! Placeholder | Value | Type   | Unit
//! ------------|-------|--------|-------
//! `icon` | A static icon | Icon | -
//! `device` | The name of device | Text | -
//! `speed_read` | Read speed | Number | Bytes per second
//! `speed_write` | Write speed | Number | Bytes per second
//!
//! # Examples
//!
//! ```toml
//! [[block]]
//! block = "disk_iostats"
//! device = "sda"
//! format = " $icon $speed_write.eng(prefix:K) "
//! ```
//!
//! Use labeled Games partition via persistent device names from /dev/disk/by-*/
//!
//! ```toml
//! [[block]]
//! block = "disk_iostats"
//! device = "disk/by-partlabel/Games"
//! format = " $icon $speed_write.eng(prefix:K) "
//! ```
//!
//! # Icons Used
//!
//! - `disk_drive` (`$icon`)

use super::prelude::*;
use crate::util::read_file;
use libc::c_ulong;
use std::ops;
use std::path::Path;
use std::time::Instant;
use tokio::fs::read_dir;
use tokio::fs::read_link;

/// Path for block devices
const BLOCK_DEVICES_PATH: &str = "/sys/class/block";

#[derive(Deserialize, Debug, SmartDefault)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub device: Option<String>,
    #[default(2.into())]
    pub interval: Seconds,
    pub format: FormatConfig,
    pub missing_format: FormatConfig,
}

pub(crate) fn prepare(config: &Config) -> Result<Arc<BlockPlan>> {
    BlockPlan::new(vec![
        OutputPlan::new(
            "main",
            config
                .format
                .with_default(" $icon $speed_read.eng(prefix:K) $speed_write.eng(prefix:K) ")?,
        )
        .icon("icon", IconChoices::one(icons::DISK_DRIVE)),
        // The "missing" output sets no values at all.
        OutputPlan::new("missing", config.missing_format.with_default(" × ")?),
    ])
}

pub(crate) async fn run(config: &Config, api: &CommonApi, plan: &Arc<BlockPlan>) -> Result<()> {
    let output_main = plan.output("main")?;
    let output_missing = plan.output("missing")?;

    let mut timer = config.interval.timer();
    let mut old_stats = None;
    let mut stats_timer = Instant::now();

    loop {
        let device = match &config.device {
            Some(device) => resolve_device(device).await,
            None => find_device().await?,
        };
        match device {
            None => {
                // The counters restart from zero when the device comes back
                old_stats = None;
                api.set_widget(output_missing.new_widget())?;
            }
            Some(device) => {
                let mut widget = output_main.new_widget();

                let new_stats = read_stats(&device).await?;
                let sector_size = read_sector_size(&device).await?;

                let mut speed_read = 0.0;
                let mut speed_write = 0.0;
                let elapsed = stats_timer.elapsed().as_secs_f64();
                stats_timer = Instant::now();
                if let Some(old_stats) = old_stats {
                    let diff = new_stats - old_stats;
                    let size_read = diff.sectors_read as u64 * sector_size;
                    let size_written = diff.sectors_written as u64 * sector_size;
                    speed_read = size_read as f64 / elapsed;
                    speed_write = size_written as f64 / elapsed;
                };
                old_stats = Some(new_stats);

                widget.set_values(map! {
                    "icon" => Value::icon(icons::DISK_DRIVE),
                    "speed_read" => Value::bytes(speed_read),
                    "speed_write" => Value::bytes(speed_write),
                    "device" => Value::text(device),
                });

                api.set_widget(widget)?;
            }
        }

        select! {
            _ = timer.tick() => continue,
            _ = api.wait_for_update_request() => continue,
        }
    }
}

/// Get the kernel name of a configured device, following persistent names such as
/// `disk/by-partlabel/Games`. Returns `None` if the device is missing.
async fn resolve_device(device: &str) -> Option<String> {
    let mut name = device.to_string();
    if let Ok(link) = read_link(Path::new("/dev/").join(device)).await
        && let Some(target) = link.file_name()
        && let Ok(target) = target.to_os_string().into_string()
    {
        name = target;
    }
    Path::new(BLOCK_DEVICES_PATH)
        .join(&name)
        .exists()
        .then_some(name)
}

async fn find_device() -> Result<Option<String>> {
    let mut sysfs_dir = read_dir(BLOCK_DEVICES_PATH)
        .await
        .error("Failed to open /sys/class/block directory")?;
    while let Some(dir) = sysfs_dir
        .next_entry()
        .await
        .error("Failed to read /sys/class/block directory")?
    {
        let path = dir.path();
        if path.join("device").exists() {
            return Ok(Some(
                dir.file_name()
                    .into_string()
                    .map_err(|_| Error::new("Invalid device filename"))?,
            ));
        }
    }

    Ok(None)
}

#[derive(Debug, Default, Clone, Copy)]
struct Stats {
    sectors_read: c_ulong,
    sectors_written: c_ulong,
}

impl ops::Sub for Stats {
    type Output = Self;

    fn sub(mut self, rhs: Self) -> Self::Output {
        self.sectors_read = self.sectors_read.wrapping_sub(rhs.sectors_read);
        self.sectors_written = self.sectors_written.wrapping_sub(rhs.sectors_written);
        self
    }
}

async fn read_stats(device: &str) -> Result<Stats> {
    let raw = read_file(Path::new(BLOCK_DEVICES_PATH).join(device).join("stat"))
        .await
        .error("Failed to read stat file")?;
    let fields: Vec<&str> = raw.split_whitespace().collect();
    Ok(Stats {
        sectors_read: fields
            .get(2)
            .error("Missing sectors read field")?
            .parse()
            .error("Failed to parse sectors read")?,
        sectors_written: fields
            .get(6)
            .error("Missing sectors written field")?
            .parse()
            .error("Failed to parse sectors written")?,
    })
}

async fn read_sector_size(device: &str) -> Result<u64> {
    if let Ok(raw) = read_file(
        Path::new(BLOCK_DEVICES_PATH)
            .join(device)
            .join("queue/hw_sector_size"),
    )
    .await
    {
        raw.parse::<u64>().error("Failed to parse HW sector size")
    } else {
        // queue/hw_sector_size didn't exist in device
        // check for a device entry that has named device as a
        // sub-directory and use that one instead for partitions
        let mut sysfs_dir = read_dir(BLOCK_DEVICES_PATH)
            .await
            .error("Failed to open /sys/class/block directory")?;
        while let Some(dir) = sysfs_dir
            .next_entry()
            .await
            .error("Failed to read /sys/class/block directory")?
        {
            let path = dir.path();
            if path.join(device).exists() {
                let raw = read_file(path.join("queue/hw_sector_size"))
                    .await
                    .error("Failed to read partition HW sector size")?;
                return raw
                    .parse::<u64>()
                    .error("Failed to parse partition HW sector size");
            }
        }
        Err(Error::new(
            "Failed to find device for partition HW sector size",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_declares_main_and_missing() {
        let plan = prepare(&Config::default()).unwrap();
        let main = plan.output("main").unwrap();
        assert_eq!(main.single_icon("icon").unwrap(), "disk_drive");
        assert!(main.format().contains_key("speed_read"));
        assert!(main.format().contains_key("speed_write"));
        let missing = plan.output("missing").unwrap();
        assert_eq!(missing.output().icon_placeholders().count(), 0);
    }

    #[test]
    fn custom_missing_format_is_used() {
        let config = Config {
            missing_format: " $device gone ".parse().unwrap(),
            ..Config::default()
        };
        let plan = prepare(&config).unwrap();
        let missing = plan.output("missing").unwrap();
        assert!(missing.format().contains_key("device"));
    }

    #[tokio::test]
    async fn missing_configured_device_is_none() {
        assert_eq!(resolve_device("i3status-rs-no-such-device").await, None);
        assert_eq!(
            resolve_device("disk/by-id/i3status-rs-no-such-device").await,
            None
        );
    }

    #[tokio::test]
    async fn present_configured_device_is_resolved() {
        // There may be no block device at all, in a container for example
        if let Some(device) = find_device().await.unwrap() {
            assert_eq!(resolve_device(&device).await, Some(device));
        }
    }
}
