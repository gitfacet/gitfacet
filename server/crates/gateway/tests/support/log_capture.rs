//! Log output of a test, the gateway's audit events included.
//!
//! Keep callsites enabled across parallel tests. Each current-thread runtime
//! captures only its own events, including those from its spawned HTTP server.

use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::Once;

thread_local! {
    static OUTPUT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

struct ThreadWriter;

impl Write for ThreadWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        OUTPUT.with_borrow_mut(|out| {
            if let Some(buf) = out {
                buf.extend_from_slice(data);
            }
        });
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct CaptureGuard;

impl CaptureGuard {
    pub fn start() -> Self {
        static GLOBAL: Once = Once::new();
        GLOBAL.call_once(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter("gitacl_gateway=trace,gitfacet::audit=info")
                .without_time()
                .with_ansi(false)
                .with_writer(|| ThreadWriter)
                .finish();
            tracing::subscriber::set_global_default(subscriber).unwrap();
        });
        assert!(OUTPUT.replace(Some(Vec::new())).is_none());
        Self
    }

    pub fn take(&self) -> String {
        String::from_utf8(OUTPUT.replace(Some(Vec::new())).unwrap()).unwrap()
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        OUTPUT.take();
    }
}
