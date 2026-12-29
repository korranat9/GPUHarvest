use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=cuda/trial.cu");
    println!("cargo::rerun-if-env-changed=NVCC");
    if env::var_os("CARGO_FEATURE_CUDA_TRIAL").is_none()
        || env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux")
    {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("cuda-worker");
    let status = Command::new(env::var_os("NVCC").unwrap_or_else(|| "nvcc".into()))
        .args(["-O2", "-arch=native", "cuda/trial.cu", "-o"])
        .arg(out)
        .status()
        .expect("cuda-trial requires the CUDA toolkit. Set NVCC to the compiler path");
    assert!(status.success(), "CUDA worker compilation failed");
}
