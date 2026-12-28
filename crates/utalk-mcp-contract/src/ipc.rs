//! Addresses of the per-installation MCP endpoint. The desktop listener and
//! the `utalk-mcp` adapter must derive the same address from the endpoint ID.

/// The Windows named pipe the desktop serves.
pub fn mcp_pipe(endpoint: &str) -> String {
    format!(r"\\.\pipe\utalk.mcp.v1.{endpoint}")
}

/// The macOS Unix socket the desktop serves. It lives in the per-user
/// temporary directory, which macOS creates with mode 0700.
#[cfg(target_os = "macos")]
pub fn mcp_socket(endpoint: &str) -> std::path::PathBuf {
    let mut buf = vec![0u8; 1024];
    // SAFETY: the buffer is writable for its advertised length.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    let dir = if n > 0 && n <= buf.len() {
        std::path::PathBuf::from(String::from_utf8_lossy(&buf[..n - 1]).into_owned())
    } else {
        std::env::temp_dir()
    };
    dir.join(format!("utalk.mcp.v1.{endpoint}.sock"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn addresses_carry_the_endpoint() {
        assert_eq!(super::mcp_pipe("ab"), r"\\.\pipe\utalk.mcp.v1.ab");
        #[cfg(target_os = "macos")]
        {
            let path = super::mcp_socket("ab");
            assert!(path.is_absolute());
            assert!(path.ends_with("utalk.mcp.v1.ab.sock"));
        }
    }
}
