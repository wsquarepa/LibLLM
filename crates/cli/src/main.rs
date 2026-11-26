use adamantine_app::writer_lock::WriterLockError;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let result = adamantine_cli::app::run().await;
    if let Err(error) = &result
        && matches!(
            error.downcast_ref::<WriterLockError>(),
            Some(WriterLockError::Held { .. })
        )
    {
        eprintln!("{error}");
        std::process::exit(adamantine_cli::cli::db::exit::WRITER_LOCK);
    }
    result
}
