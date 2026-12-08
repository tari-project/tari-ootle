// Copyright 2025 The Tari Project
// SPDX-License-Identifier: BSD-3-Clause

use std::{io, path::Path};

use tempfile::tempdir;
use thiserror::Error;
use wasm_opt::{Feature, OptimizationError, OptimizationOptions, Pass};

#[derive(Debug, Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    IO(#[from] io::Error),
    #[error("Optimization error: {0}")]
    Optimization(#[from] OptimizationError),
    #[error("Invalid file after optimization: {0}")]
    InvalidFile(String),
    #[error("Task join error: {0}")]
    Join(#[from] tokio::task::JoinError),
}

/// Optimizes a WebAssembly (WASM) template binary to reduce its size.
///
/// # Arguments
///
/// * `template_binary` - The original WASM binary to optimize
///
/// # Returns
///
/// A `Result` containing either the optimized WASM binary as a `Vec<u8>` or an `Error`
///
/// # Errors
///
/// Returns an error if:
/// - There are I/O errors when creating temporary files
/// - The optimization process fails
pub async fn optimize_wasm_template(template_binary: &[u8]) -> Result<Vec<u8>, Error> {
    optimize_wasm_template_async(template_binary, run_wasm_opt).await
}

async fn optimize_wasm_template_async<F>(template_binary: &[u8], optimizer: F) -> Result<Vec<u8>, Error>
where F: FnOnce(&Path, &Path) -> Result<(), OptimizationError> + Send + 'static {
    let template_binary = template_binary.to_vec();
    tokio::task::spawn_blocking(move || optimize_wasm_template_with(&template_binary, optimizer)).await?
}

fn run_wasm_opt(input_file_path: &Path, output_file_path: &Path) -> Result<(), OptimizationError> {
    OptimizationOptions::new_optimize_for_size()
        .enable_feature(Feature::BulkMemory)
        .enable_feature(Feature::ReferenceTypes)
        .disable_feature(Feature::Simd)
        .disable_feature(Feature::RelaxedSimd)
        // The engine rejects a published template carrying any custom section other than
        // `tari_tdef` (`WasmModule::validate`). Strip the toolchain-emitted `name`,
        // `producers` and `target_features` sections so the optimized binary is accepted.
        .add_pass(Pass::StripDebug)
        .add_pass(Pass::StripProducers)
        .add_pass(Pass::StripTargetFeatuers)
        .run(input_file_path, output_file_path)
}

fn optimize_wasm_template_with<F>(template_binary: &[u8], optimizer: F) -> Result<Vec<u8>, Error>
where F: FnOnce(&Path, &Path) -> Result<(), OptimizationError> {
    let temp_dir = tempdir()?;

    // create temporary input file
    let input_file_path = temp_dir.path().join("input.wasm");
    let output_file_path = temp_dir.path().join("output.wasm");
    std::fs::write(&input_file_path, template_binary)?;

    optimizer(&input_file_path, &output_file_path)?;

    let result = std::fs::read(&output_file_path)?;

    if result.is_empty() {
        return Err(Error::InvalidFile("Empty file".to_string()));
    }

    temp_dir.close()?;

    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::mpsc, time::Duration};

    use super::*;

    #[tokio::test]
    async fn cancelled_future_keeps_temp_dir_alive_until_blocking_optimizer_completes_and_cleans_up() {
        let (started_tx, started_rx) = mpsc::channel::<(PathBuf, PathBuf)>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();

        let task = tokio::spawn(async move {
            let res = optimize_wasm_template_async(b"\0asm\x01\0\0\0", move |input, output| {
                let dir = input.parent().unwrap().to_path_buf();
                started_tx.send((dir, input.to_path_buf())).unwrap();
                release_rx.recv().unwrap();
                std::fs::copy(input, output).unwrap();
                done_tx.send(()).unwrap();
                Ok(())
            })
            .await;
            res
        });

        let (dir_path, input_path) = tokio::task::spawn_blocking(move || {
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();

        // Cancel the outer async future while the blocking optimizer is still running.
        task.abort();
        drop(task.await);

        assert!(dir_path.exists(), "temp dir must stay alive while optimizer runs");
        assert!(input_path.exists(), "input.wasm must stay alive while optimizer runs");

        release_tx.send(()).unwrap();
        tokio::task::spawn_blocking(move || {
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        })
        .await
        .unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while dir_path.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "temp dir {} was not cleaned up after blocking task finished",
                dir_path.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn optimizes_minimal_valid_wasm_module() {
        let output = optimize_wasm_template(b"\0asm\x01\0\0\0").await.unwrap();
        assert!(output.starts_with(b"\0asm\x01\0\0\0"));
    }
}
