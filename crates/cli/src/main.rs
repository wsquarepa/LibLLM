use adamantine_app::writer_lock::WriterLockError;
use adamantine_cli::exit;
use adamantine_storage::DbError;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let result = adamantine_cli::app::run().await;
    if let Err(error) = &result {
        let code = if matches!(
            error.downcast_ref::<WriterLockError>(),
            Some(WriterLockError::Held { .. })
        ) {
            Some(exit::WRITER_LOCK)
        } else if matches!(
            error.downcast_ref::<DbError>(),
            Some(DbError::SchemaOutdated { .. })
        ) {
            Some(exit::SCHEMA_OUTDATED)
        } else if matches!(
            error.downcast_ref::<DbError>(),
            Some(DbError::Missing { .. })
        ) {
            Some(exit::FAILURE)
        } else {
            None
        };
        if let Some(code) = code {
            eprintln!("{error:#}");
            std::process::exit(code);
        }
    }
    result
}
