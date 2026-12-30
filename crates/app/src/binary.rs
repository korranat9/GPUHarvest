use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};
pub const DIGEST: &str = "23c3719c7f949d6074fd3505928116df52de0e95e18a0a9e8c966b276b08e4ee";
const LIMIT: u64 = 16 << 20;

// The benchmark uses these exact bytes even if the source is replaced later.
pub fn verified(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_file(), "expected a regular file");
    let file = File::open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && info.len() <= LIMIT,
        "expected a regular file up to 16 MiB"
    );
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "file exceeds 16 MiB");
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == DIGEST,
        "unapproved binary digest"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_size_type_and_contents() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(verified(dir.path()).is_err());
        let path = dir.path().join("miner");
        std::fs::write(&path, b"unknown")?;
        assert!(verified(&path).is_err_and(|e| e.to_string().contains("digest")));
        File::create(&path)?.set_len(LIMIT + 1)?;
        assert!(verified(&path).is_err_and(|e| e.to_string().contains("16 MiB")));
        Ok(())
    }
}
