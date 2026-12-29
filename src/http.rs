//! Shared blocking HTTPS downloads. Only initialize TLS for actual transfers.
use crate::Result;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    time::Duration,
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub(crate) fn client(redirects: u32) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .max_redirects(redirects)
        .tls_config(tls)
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("CLIHub")
        .build()
        .new_agent()
}
pub(crate) fn fetch(url: &str, out: &Path, limit: u64) -> Result<()> {
    let client = client(10);
    let mut response = client.get(url).call()?;
    if !response.status().is_success() {
        return Err("HTTPS download failed".into());
    }
    let mut dest = File::create(out)?;
    if io::copy(
        &mut response.body_mut().as_reader().take(limit + 1),
        &mut dest,
    )? > limit
    {
        return Err("Download exceeds size limit".into());
    }
    Ok(())
}

#[test]
fn rejects_plain_http_before_writing() {
    let file = tempfile::NamedTempFile::new().unwrap();
    assert!(fetch("http://127.0.0.1:1", file.path(), 100).is_err());
    assert_eq!(file.as_file().metadata().unwrap().len(), 0);
}
