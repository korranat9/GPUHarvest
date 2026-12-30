mod api;
mod binary;
mod dry_run;
#[cfg(any(target_os = "linux", test))]
mod inspect;
mod market;
mod miner;
#[cfg(all(target_os = "linux", feature = "miner-bench"))]
mod offline;
mod pearl;
mod pool;
mod shadow;
mod shares;
mod simulator;
mod store;
#[cfg(any(target_os = "linux", test))]
mod telemetry;
#[cfg(any(test, all(target_os = "linux", feature = "cuda-trial")))]
mod trial;
#[cfg(any(test, target_os = "linux"))]
mod trial_state;

use anyhow::Result;
use clap::{Parser, Subcommand};
use gpuharvest_core::{Event, Profile, Request};
use serde::Serialize;
use std::path::PathBuf;
use store::Store;

#[derive(Parser)]
#[command(
    version,
    about = "GPUHarvest • GPU monitoring and scheduling simulations"
)]
struct Cli {
    /// Simulator journal (SQLite).
    #[arg(long, default_value = "gpuharvest.db", global = true)]
    db: PathBuf,
    /// Preview a transition without changing the journal.
    #[arg(long, global = true)]
    dry_run: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the bundled handoff without accessing hardware.
    Doctor,
    /// Read an Ergo pool account using a public BTC address file.
    PoolStatus {
        #[arg(long)]
        address_file: PathBuf,
    },
    /// Supervise one bounded 2Miners Ergo session on Linux.
    #[cfg(all(target_os = "linux", feature = "live-trial"))]
    MinerLive(offline::live::Options),
    /// Summarize lolMiner share messages from standard input.
    MinerShares,
    /// Verify a Linux lolMiner 1.98a binary without executing it.
    MinerCheck {
        binary: PathBuf,
    },
    /// Check a pinned lolMiner binary or run a single offline GPU experiment.
    #[cfg(all(target_os = "linux", feature = "miner-bench"))]
    MinerBench(offline::Options),
    /// Report physical GPU readiness without starting a worker.
    #[cfg(all(target_os = "linux", feature = "miner-bench"))]
    MinerPreflight {
        #[arg(long)]
        gpu: u32,
        #[arg(long, value_parser = ["AUTOLYKOS2", "ETCHASH"])]
        algorithm: String,
    },
    /// Read one single-algorithm Rigel snapshot from loopback.
    MinerStats {
        #[arg(long)]
        port: u16,
    },
    /// Measure an already running local Rigel API or replay a synthetic recording.
    Benchmark {
        #[arg(long, required_unless_present = "replay", conflicts_with = "replay")]
        port: Option<u16>,
        #[arg(long)]
        replay: Option<PathBuf>,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(0..=600))]
        warmup_s: u32,
        #[arg(long, default_value_t = 31, value_parser = clap::value_parser!(u32).range(3..=300))]
        samples: u32,
    },
    /// Fetch public NiceHash and Bitkub quotes and optionally price a benchmark.
    Market {
        #[arg(long, requires_all = ["tariff_milli_thb_kwh", "fee_bps"])]
        benchmark: Option<PathBuf>,
        #[arg(long, requires = "benchmark")]
        tariff_milli_thb_kwh: Option<u32>,
        #[arg(long, requires = "benchmark")]
        fee_bps: Option<u16>,
    },
    /// Replay the bundled two-GPU handoff or a JSON event array.
    Replay {
        file: Option<PathBuf>,
    },
    /// Compare fictional background profiles over a simulated 24-hour horizon.
    Compare {
        file: Option<PathBuf>,
    },
    /// Replay a synthetic automation session, including leases and costs.
    Simulate {
        file: Option<PathBuf>,
    },
    /// Show the current simulation and decision reasons.
    Status,
    /// List simulated devices.
    Gpus,
    /// Check Linux GPU visibility and show read-only first-run guidance.
    #[cfg(target_os = "linux")]
    Setup,
    /// Read real GPU telemetry once via /usr/bin/nvidia-smi (Linux only).
    #[cfg(target_os = "linux")]
    Inspect,
    /// Check eligibility for a bounded two-GPU CUDA handoff.
    #[cfg(all(target_os = "linux", feature = "cuda-trial"))]
    CudaTrial {
        /// Launch the embedded CUDA diagnostics after preflight.
        #[arg(long)]
        execute: bool,
        /// Permit sharing idle devices with resident GPU clients.
        #[arg(long)]
        allow_resident: bool,
    },
    /// Inspect or pause local CUDA diagnostics. Resume only clears the pause.
    #[cfg(target_os = "linux")]
    CudaControl {
        #[arg(value_enum)]
        action: trial_state::storage::Action,
    },
    /// Read NVIDIA telemetry continuously and host a loopback dashboard.
    #[cfg(target_os = "linux")]
    Monitor {
        #[command(flatten)]
        market: market::Options,
        /// Show the latest local CUDA diagnostic alongside GPU telemetry.
        #[arg(long)]
        show_trial: bool,
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
    /// Simulate automatic scheduling against a trusted local GPUHarvest monitor.
    Shadow {
        #[command(flatten)]
        options: shadow::Options,
        /// Local SQLite file for this monitor's simulated history and totals.
        #[arg(long, default_value = "shadow.db")]
        ledger: PathBuf,
    },
    /// Start the local scenario viewer and optional authenticated simulator API.
    Serve {
        #[command(flatten)]
        market: market::Options,
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
    /// Reserve a whole group. Memory is required per GPU.
    Request {
        id: String,
        #[arg(long, value_parser = ["game","media","inference","background"])]
        profile: String,
        #[arg(long, value_delimiter = ',', required = true)]
        gpus: Vec<String>,
        #[arg(long)]
        memory_mib: u32,
        #[arg(long, default_value_t = 300)]
        ttl_s: u32,
    },
    Renew {
        id: String,
        generation: u64,
        ttl_s: u32,
    },
    /// Cancel a pending request or begin a drain.
    Release {
        id: String,
        generation: u64,
    },
    /// Simulate a confirmed drain for a generation.
    Verify {
        id: String,
        generation: u64,
    },
    /// Advance the virtual clock by seconds.
    Advance {
        seconds: u32,
    },
    Pause,
    Resume,
    /// Fence outstanding grants and require new drain confirmations.
    Restart,
    /// Apply one JSON event, including observations and policy changes.
    Apply {
        event: String,
    },
}

fn print_json(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let Cli {
        db,
        dry_run,
        command,
    } = Cli::parse();
    let event = match command {
        #[cfg(all(target_os = "linux", feature = "miner-bench"))]
        Command::MinerPreflight { gpu, algorithm } => {
            return print_json(&offline::preflight(gpu, &algorithm)?);
        }
        #[cfg(all(target_os = "linux", feature = "miner-bench"))]
        Command::MinerBench(options) => {
            anyhow::ensure!(
                !(dry_run && options.execute),
                "--dry-run conflicts with --execute"
            );
            return print_json(&offline::run(options)?);
        }
        Command::MinerStats { port } => return print_json(&miner::inspect(port)?),
        Command::Benchmark {
            port,
            replay,
            warmup_s,
            samples,
        } => {
            let report = match replay {
                Some(path) => miner::replay(&std::fs::read(path)?)?,
                None => miner::benchmark(port.expect("clap requires port"), warmup_s, samples)?,
            };
            return print_json(&report);
        }
        Command::Market {
            benchmark,
            tariff_milli_thb_kwh,
            fee_bps,
        } => {
            let quote = market::fetch()?;
            if let (Some(path), Some(tariff_milli_thb_kwh), Some(fee_bps)) =
                (benchmark, tariff_milli_thb_kwh, fee_bps)
            {
                let inputs = market::Inputs {
                    benchmark: serde_json::from_slice(&std::fs::read(path)?)?,
                    tariff_milli_thb_kwh,
                    fee_bps,
                };
                let estimates = quote.project(&inputs, market::now())?;
                return print_json(&serde_json::json!({"quote":quote,
                    "benchmark_source":inputs.benchmark.source, "estimated_24h":estimates,
                    "tariff_milli_thb_kwh":tariff_milli_thb_kwh, "fee_bps":fee_bps}));
            }
            return print_json(&quote);
        }
        Command::MinerCheck { binary } => {
            binary::verified(&binary)?;
            return print_json(
                &serde_json::json!({"verified_sha256":binary::DIGEST,"executed":false,"release":"lolMiner 1.98a Linux"}),
            );
        }
        Command::MinerShares => return print_json(&shares::summarize(std::io::stdin().lock())?),
        Command::PoolStatus { address_file } => return print_json(&pool::fetch(&address_file)?),
        #[cfg(all(target_os = "linux", feature = "live-trial"))]
        Command::MinerLive(opts) => {
            anyhow::ensure!(
                !dry_run || !opts.execute,
                "--dry-run conflicts with --execute"
            );
            return print_json(&offline::live::run(opts)?);
        }
        Command::Doctor => {
            let events: Vec<Event> = serde_json::from_str(simulator::DEMO)?;
            let frames = simulator::replay(&events)?;
            anyhow::ensure!(
                frames
                    .last()
                    .is_some_and(|s| s.leases.values().all(|l| !l.holds_devices())),
                "handoff incomplete"
            );
            println!(
                "OK • simulator • 2 virtual GPUs • {} events • no hardware access",
                events.len()
            );
            return Ok(());
        }
        Command::Simulate { file } => {
            let json = match file {
                Some(path) => std::fs::read_to_string(path)?,
                None => dry_run::EXAMPLE.into(),
            };
            return print_json(&dry_run::run(&serde_json::from_str(&json)?)?);
        }
        Command::Compare { file } => {
            let json = match file {
                Some(path) => std::fs::read_to_string(path)?,
                None => simulator::MINING.into(),
            };
            let scenario: gpuharvest_core::economics::Scenario = serde_json::from_str(&json)?;
            return print_json(&scenario.evaluate().map_err(anyhow::Error::msg)?);
        }
        Command::Replay { file } => {
            let json = match file {
                Some(path) => std::fs::read_to_string(path)?,
                None => simulator::DEMO.into(),
            };
            let events: Vec<Event> = serde_json::from_str(&json)?;
            return print_json(&simulator::replay(&events)?);
        }
        #[cfg(target_os = "linux")]
        Command::Setup => return print_json(&telemetry::setup::check()),
        #[cfg(target_os = "linux")]
        Command::Inspect => return print_json(&inspect::read()?),
        #[cfg(all(target_os = "linux", feature = "cuda-trial"))]
        Command::CudaTrial {
            execute,
            allow_resident,
        } => {
            anyhow::ensure!(!(dry_run && execute), "--dry-run conflicts with --execute");
            return print_json(&trial::linux::run(execute, allow_resident)?);
        }
        #[cfg(target_os = "linux")]
        Command::CudaControl { action } => {
            anyhow::ensure!(!dry_run, "cuda-control does not support --dry-run");
            return print_json(&trial_state::storage::State::local()?.control(action)?);
        }
        #[cfg(target_os = "linux")]
        Command::Monitor {
            port,
            show_trial,
            market,
        } => {
            anyhow::ensure!(!dry_run, "monitor requires live hardware access");
            return api::monitor(port, show_trial, market.load()?).await;
        }
        Command::Shadow { options, ledger } => return shadow::serve(options, &ledger).await,
        Command::Serve { port, market } => {
            anyhow::ensure!(!dry_run, "serve does not support --dry-run");
            return api::serve(port, &db, market.load()?).await;
        }
        Command::Status | Command::Gpus => {
            let state = Store::open(&db, true).await?.run(None, true).await?;
            return if matches!(command, Command::Gpus) {
                print_json(&state.devices)
            } else {
                print_json(&state)
            };
        }
        Command::Request {
            id,
            profile,
            gpus,
            memory_mib,
            ttl_s,
        } => {
            let profile: Profile = serde_json::from_value(profile.into())?;
            Event::Request {
                request: Request {
                    id,
                    profile,
                    gpus,
                    memory_mib,
                    ttl_s,
                },
            }
        }
        Command::Renew {
            id,
            generation,
            ttl_s,
        } => Event::Renew {
            id,
            generation,
            ttl_s,
        },
        Command::Release { id, generation } => Event::Release { id, generation },
        Command::Verify { id, generation } => Event::Verify { id, generation },
        Command::Advance { seconds } => Event::Advance { seconds },
        Command::Pause => Event::Pause { paused: true },
        Command::Resume => Event::Pause { paused: false },
        Command::Restart => Event::Restart,
        Command::Apply { event } => serde_json::from_str(&event)?,
    };
    print_json(
        &Store::open(&db, dry_run)
            .await?
            .run(Some(event), dry_run)
            .await?,
    )
}
