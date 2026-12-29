use anyhow::{Context, Result, ensure};
use std::time::Duration;

/// Trapezoidal integration across the two board power samples at the ends of
/// each interval. This includes idle and resident workloads on the same card.
#[derive(Default)]
pub(super) struct Window {
    pub duration: Duration,
    energy_mj: [f64; 2],
}

impl Window {
    pub fn add(&mut self, dt: Duration, before: [u32; 2], after: [u32; 2]) -> Result<()> {
        ensure!(dt < Duration::from_secs(1), "gap in board power samples");
        self.duration += dt;
        for (i, energy) in self.energy_mj.iter_mut().enumerate() {
            *energy += dt.as_secs_f64() * (f64::from(before[i]) + f64::from(after[i])) / 2.0;
        }
        Ok(())
    }

    pub fn energy(&self, gpu: u32) -> u64 {
        self.energy_mj[gpu as usize].round() as u64
    }
}

pub(super) fn parse(output: &str) -> Result<(u32, f64)> {
    let mut parts = output.split_whitespace();
    let count = parts.next().context("missing batch count")?.parse()?;
    let mean: f64 = parts.next().context("missing kernel timing")?.parse()?;
    ensure!(
        count > 0 && mean.is_finite() && mean > 0.0 && parts.next().is_none(),
        "invalid worker measurements"
    );
    Ok((count, mean))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrates_each_board_over_uneven_intervals() -> Result<()> {
        let mut window = Window::default();
        window.add(Duration::from_millis(100), [1000, 2000], [2000, 2000])?;
        window.add(Duration::from_millis(250), [2000, 2000], [4000, 2000])?;
        assert_eq!(window.energy(0), 900);
        assert_eq!(window.energy(1), 700);
        assert_eq!(window.duration.as_millis(), 350);
        assert!(window.add(Duration::from_secs(1), [1, 1], [1, 1]).is_err());
        Ok(())
    }

    #[test]
    fn reject_partial_or_invalid_worker_output() -> Result<()> {
        assert_eq!(parse("11 8.5\n")?, (11, 8.5));
        for data in ["1", "0 10", "1 -1", "1 inf", "1 NaN", "1 50 extra"] {
            assert!(parse(data).is_err());
        }
        Ok(())
    }
}
