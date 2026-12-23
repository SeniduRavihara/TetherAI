use slint::ComponentHandle;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tether_ui::app::open()?.run()?;
    Ok(())
}
