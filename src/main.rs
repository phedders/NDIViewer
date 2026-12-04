use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use ndi_viewer::app;
use ndi_viewer::cli::{self, Args};
use ndi_viewer::ndi::NdiRuntime;
use ndi_viewer::transport::TransportMonitor;

fn main() -> Result<()> {
    let args = Args::parse();
    init_logging(args.verbose);

    if args.scan {
        return cli::scan_local(args.scan_timeout_ms);
    }

    // Install the private NDI config before loading the runtime. This also
    // applies --discovery-server for list mode and the GUI.
    let transport = TransportMonitor::install(args.discovery_server.as_deref());

    let runtime = NdiRuntime::load(args.ndi_lib.as_deref())?;
    cli::log_version(&runtime);

    if args.info {
        cli::print_info(&runtime);
        return Ok(());
    }

    if args.list {
        return cli::list_sources(
            runtime,
            args.discovery_options(),
            Duration::from_secs(args.discover_timeout.max(1)),
        );
    }

    app::run(runtime, args, transport)
}

fn init_logging(verbose: u8) {
    let default_filter = match verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter));
    builder.format_timestamp_millis();
    let _ = builder.try_init();
}
