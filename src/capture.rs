//! Screenshots of the hidden desktop: grim, optional downscaling, crop/zoom.

use std::io::Cursor;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use image::ImageFormat;
use image::imageops::FilterType;

use crate::session::{SessionInfo, child_command};
use crate::sway::Rect;

/// Result of waiting for the screen (or region) to stop changing.
#[derive(Debug, Clone)]
pub struct SettleResult {
    pub settled: bool,
    pub elapsed_ms: u64,
    pub frames: u32,
    pub changed: bool,
    pub shot: Shot,
}

/// A captured PNG. Screen coordinates of image pixel (ix, iy) are
/// `origin + (ix, iy) / scale`.
#[derive(Debug, Clone)]
pub struct Shot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub origin: (i32, i32),
}

/// Default longest image edge; larger captures are scaled down.
pub const DEFAULT_MAX_EDGE: u32 = 1568;

pub fn max_edge() -> u32 {
    std::env::var("BACKDESK_MAX_EDGE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_MAX_EDGE)
}

/// The scale to apply: the requested one (default 1.0), reduced so the longest edge
/// fits `max_edge`, never enlarging.
pub fn fit_scale(w: u32, h: u32, max_edge: u32, requested: Option<f64>) -> f64 {
    let fit = max_edge as f64 / w.max(h).max(1) as f64;
    requested.unwrap_or(1.0).min(fit).min(1.0)
}

/// Captures the whole output, or `region` (screen coordinates), as PNG.
pub async fn screenshot(
    info: &SessionInfo,
    region: Option<Rect>,
    scale: Option<f64>,
) -> anyhow::Result<Shot> {
    let mut args: Vec<String> = Vec::new();
    if let Some(r) = region {
        args.push("-g".into());
        args.push(format!("{},{} {}x{}", r.x, r.y, r.width, r.height));
    }
    args.extend(["-t".into(), "png".into(), "-".into()]);
    let out = child_command(info, "grim", &args)
        .output()
        .await
        .context("running grim")?;
    if !out.status.success() {
        bail!("grim failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let img = image::load_from_memory_with_format(&out.stdout, ImageFormat::Png)
        .context("decoding grim output")?;
    let scale = fit_scale(img.width(), img.height(), max_edge(), scale);
    let img = if scale < 1.0 {
        let w = ((img.width() as f64) * scale).round().max(1.0) as u32;
        let h = ((img.height() as f64) * scale).round().max(1.0) as u32;
        img.resize_exact(w, h, FilterType::Triangle)
    } else {
        img
    };
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
    Ok(Shot {
        width: img.width(),
        height: img.height(),
        png,
        scale,
        origin: region.map(|r| (r.x, r.y)).unwrap_or((0, 0)),
    })
}

/// Full-resolution crop of `size` centred on (x, y), kept inside the output.
pub async fn zoom(info: &SessionInfo, x: i32, y: i32, size: (u32, u32)) -> anyhow::Result<Shot> {
    let (ow, oh) = (info.size.0 as i32, info.size.1 as i32);
    let w = (size.0 as i32).clamp(1, ow);
    let h = (size.1 as i32).clamp(1, oh);
    let rx = (x - w / 2).clamp(0, ow - w);
    let ry = (y - h / 2).clamp(0, oh - h);
    screenshot(info, Some(Rect { x: rx, y: ry, width: w, height: h }), None).await
}

/// Polls screenshots until frames stay identical for `quiet` or `timeout` elapses.
pub async fn wait_settle(
    info: &SessionInfo,
    region: Option<Rect>,
    scale: Option<f64>,
    quiet: Duration,
    timeout: Duration,
) -> anyhow::Result<SettleResult> {
    let start = Instant::now();
    let mut last = screenshot(info, region, scale).await?;
    let mut last_change = Instant::now();
    let mut frames: u32 = 1;
    let mut changed = false;
    let poll = Duration::from_millis(80);

    loop {
        if last_change.elapsed() >= quiet {
            return Ok(SettleResult {
                settled: true,
                elapsed_ms: start.elapsed().as_millis() as u64,
                frames,
                changed,
                shot: last,
            });
        }
        if start.elapsed() >= timeout {
            return Ok(SettleResult {
                settled: false,
                elapsed_ms: start.elapsed().as_millis() as u64,
                frames,
                changed,
                shot: last,
            });
        }
        let remain = timeout.saturating_sub(start.elapsed());
        tokio::time::sleep(poll.min(remain)).await;
        let next = screenshot(info, region, scale).await?;
        frames += 1;
        if next.png != last.png {
            changed = true;
            last_change = Instant::now();
        }
        last = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_scale_cases() {
        assert_eq!(fit_scale(1536, 960, 1568, None), 1.0);
        assert!((fit_scale(3000, 1000, 1568, None) - 1568.0 / 3000.0).abs() < 1e-9);
        assert_eq!(fit_scale(1536, 960, 1568, Some(0.5)), 0.5);
        assert_eq!(fit_scale(1536, 960, 1568, Some(2.0)), 1.0);
    }
}
