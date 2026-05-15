pub async fn handle_status() -> anyhow::Result<()> {
    println!("System status requires a running daemon.");
    println!("Use `kxai start` to run in daemon mode, then query status from another terminal.");
    println!("In single-process mode, task results are printed after `kxai task create` completes.");
    Ok(())
}
