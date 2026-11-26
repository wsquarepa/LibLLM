use libllm_app::writer_lock::WriterLockError;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let result = libllm_cli::app::run().await;
    if let Err(error) = &result
        && matches!(
            error.downcast_ref::<WriterLockError>(),
            Some(WriterLockError::Held { .. })
        )
    {
        eprintln!("{error}");
        std::process::exit(libllm_cli::cli::db::exit::WRITER_LOCK);
    }
    result
}
