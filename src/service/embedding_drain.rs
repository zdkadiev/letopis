use super::{
    CacheDatabase, Clock, DrainOutcome, EmbeddingConfig, EmbeddingError, EmbeddingErrorKind,
    EmbeddingProvider, EmbeddingResult, EmbeddingService, EmbeddingWork, FileLocker, FileReader,
    MarkdownCodec, StorageError, StorageErrorKind, TransactionError, VectorDatabase, VectorOutcome,
    utils::{
        get_embedding_dimensions, map_error_to_embedding_internal_error,
        map_file_error_to_embedding_error, map_storage_transaction_error_to_embedding_error,
    },
};
use crate::domain::{KnowledgeId, RepoPath, Sha256};
use crate::utils::EMBED_LOCK_PATH;
use std::{collections::BTreeSet, path::Path, time::Duration};

const RETRY_DELAY: Duration = Duration::from_secs(1);

/// Processes document embeddings under the exclusive drain lock.
pub(super) struct EmbeddingDrainService<'a, C, V, F, P> {
    vector_database: &'a V,
    cache: &'a C,
    file_reader: &'a F,
    markdown: &'a dyn MarkdownCodec,
    inference: &'a EmbeddingService<P>,
    clock: &'a dyn Clock,
}

impl<'a, C: CacheDatabase, V: VectorDatabase, F: FileReader + FileLocker, P: EmbeddingProvider>
    EmbeddingDrainService<'a, C, V, F, P>
{
    pub(super) fn new(
        cache: &'a C,
        vector_database: &'a V,
        file_reader: &'a F,
        markdown: &'a dyn MarkdownCodec,
        inference: &'a EmbeddingService<P>,
        clock: &'a dyn Clock,
    ) -> Self {
        Self {
            cache,
            vector_database,
            file_reader,
            markdown,
            inference,
            clock,
        }
    }

    pub(super) fn drain(&self, config: &EmbeddingConfig) -> EmbeddingResult<DrainOutcome> {
        let Some(_guard) = self
            .file_reader
            .lock_try_acquire_by_path(Path::new(EMBED_LOCK_PATH))
            .map_err(map_error_to_embedding_internal_error)?
        else {
            return Ok(DrainOutcome::AlreadyRunning);
        };
        self.drain_ready(config)
    }

    fn drain_ready(&self, config: &EmbeddingConfig) -> EmbeddingResult<DrainOutcome> {
        let mut skipped = BTreeSet::<KnowledgeId>::new();
        let mut after = None;
        loop {
            let next = self
                .cache
                .with_read_tx(|| {
                    self.cache
                        .nodes_get_by_kind_and_search_hash_and_attempts_and_uri(
                            &config.get_identity(),
                            config.get_max_attempts(),
                            after.as_ref(),
                        )
                })
                .map_err(map_storage_transaction_error_to_embedding_error)?;
            let work = match next {
                VectorOutcome::ConfigChanged => return Ok(DrainOutcome::ConfigChanged),
                VectorOutcome::Current(None) => return self.prune(config),
                VectorOutcome::Current(Some(work)) => work,
            };
            if skipped.contains(&work.id) {
                after = Some(work.id);
                continue;
            }
            let prepared = match self.prepare_text(&work) {
                Ok(None) => {
                    after = Some(work.id.clone());
                    skipped.insert(work.id);
                    continue;
                }
                Ok(Some(text)) => Ok(text),
                Err(error) => Err(error),
            };
            if self.process_work(config, &work, prepared)? == DrainOutcome::ConfigChanged {
                return Ok(DrainOutcome::ConfigChanged);
            }
            after = None;
        }
    }

    fn prune(&self, config: &EmbeddingConfig) -> EmbeddingResult<DrainOutcome> {
        let outcome = self
            .vector_database
            .with_write_tx(&config.get_identity(), || {
                self.vector_database.prune_unreferenced()
            })
            .map_err(map_storage_transaction_error_to_embedding_error)?;
        Ok(match outcome {
            VectorOutcome::Current(()) => DrainOutcome::Complete,
            VectorOutcome::ConfigChanged => DrainOutcome::ConfigChanged,
        })
    }

    fn prepare_text(&self, work: &EmbeddingWork) -> EmbeddingResult<Option<String>> {
        #[cfg(test)]
        super::embedding_index::tests::reach_checkpoint("prepare");
        let path = RepoPath::parse(work.id.as_str().split('#').next().unwrap_or_default())
            .map_err(map_error_to_embedding_internal_error)?;
        let Some(bytes) = self
            .file_reader
            .file_get_bytes_by_path(Path::new(path.as_str()))
            .map_err(map_file_error_to_embedding_error)?
        else {
            return Ok(None);
        };
        let parsed = self
            .markdown
            .file_parse(&path, &bytes)
            .map_err(|_| EmbeddingError::new(EmbeddingErrorKind::Input))?;
        Ok(parsed
            .and_then(|file| {
                file.elements.into_iter().find(|element| {
                    element.element.id == work.id && element.search_hash == work.search_hash
                })
            })
            .map(|element| element.search_text))
    }

    fn process_work(
        &self,
        config: &EmbeddingConfig,
        work: &EmbeddingWork,
        text: EmbeddingResult<String>,
    ) -> EmbeddingResult<DrainOutcome> {
        let VectorOutcome::Current(dimensions) =
            get_embedding_dimensions(self.vector_database, config)?
        else {
            return Ok(DrainOutcome::ConfigChanged);
        };
        match self.reserve(config, &work.search_hash)? {
            VectorOutcome::ConfigChanged => return Ok(DrainOutcome::ConfigChanged),
            VectorOutcome::Current(false) => return Ok(DrainOutcome::Complete),
            VectorOutcome::Current(true) => {}
        }
        #[cfg(test)]
        super::embedding_index::tests::reach_checkpoint("reserved");
        let text = match text {
            Ok(text) => text,
            Err(error) => return self.finish_failure(config, &work.search_hash, &error),
        };
        let vector = match self.inference.compute_vector(config, &text, dimensions) {
            Ok(vector) => vector,
            Err(error) => return self.finish_failure(config, &work.search_hash, &error),
        };
        match self.publish_vector(config, &work.search_hash, &vector) {
            Ok(VectorOutcome::ConfigChanged) => Ok(DrainOutcome::ConfigChanged),
            Ok(VectorOutcome::Current(())) => Ok(DrainOutcome::Complete),
            Err(error) if error.get_kind() == EmbeddingErrorKind::InvalidResponse => {
                self.finish_failure(config, &work.search_hash, &error)
            }
            Err(error) => Err(error),
        }
    }

    fn reserve(
        &self,
        config: &EmbeddingConfig,
        search_hash: &Sha256,
    ) -> EmbeddingResult<VectorOutcome<bool>> {
        self.vector_database
            .with_write_tx(&config.get_identity(), || {
                self.vector_database
                    .embed_failures_upsert_by_search_hash_and_attempts(
                        search_hash,
                        config.get_max_attempts(),
                    )
            })
            .map_err(map_storage_transaction_error_to_embedding_error)
    }

    fn finish_failure(
        &self,
        config: &EmbeddingConfig,
        search_hash: &Sha256,
        error: &EmbeddingError,
    ) -> EmbeddingResult<DrainOutcome> {
        if matches!(
            self.record_failure(config, search_hash, error)?,
            VectorOutcome::ConfigChanged
        ) {
            return Ok(DrainOutcome::ConfigChanged);
        }
        let failure = self
            .vector_database
            .with_read_tx(&config.get_identity(), || {
                self.vector_database
                    .embed_failures_get_by_search_hash(search_hash)
            })
            .map_err(map_storage_transaction_error_to_embedding_error)?;
        match failure {
            VectorOutcome::ConfigChanged => return Ok(DrainOutcome::ConfigChanged),
            VectorOutcome::Current(Some(failure))
                if failure.attempts < config.get_max_attempts() =>
            {
                self.clock
                    .clock_wait(RETRY_DELAY)
                    .map_err(map_error_to_embedding_internal_error)?;
            }
            VectorOutcome::Current(_) => {}
        }
        Ok(DrainOutcome::Complete)
    }

    fn record_failure(
        &self,
        config: &EmbeddingConfig,
        search_hash: &Sha256,
        error: &EmbeddingError,
    ) -> EmbeddingResult<VectorOutcome<()>> {
        self.vector_database
            .with_write_tx(&config.get_identity(), || {
                self.vector_database
                    .embed_failures_update_by_search_hash(search_hash, &error.to_string())
                    .map(|_| ())
            })
            .map_err(map_storage_transaction_error_to_embedding_error)
    }

    fn publish_vector(
        &self,
        config: &EmbeddingConfig,
        search_hash: &Sha256,
        vector: &[f32],
    ) -> EmbeddingResult<VectorOutcome<()>> {
        self.vector_database
            .with_write_tx(&config.get_identity(), || {
                self.vector_database
                    .store_vector(search_hash, vector, vector.len())
                    .map(|_| ())
                    .map_err(map_storage_error_to_embedding_invalid_response_error)
            })
            .map_err(map_embedding_transaction_error_to_embedding_error)
    }
}

fn map_embedding_transaction_error_to_embedding_error(
    error: TransactionError<EmbeddingError>,
) -> EmbeddingError {
    match error {
        TransactionError::Operation(error) => error,
        TransactionError::Storage(error) => {
            EmbeddingError::new_with_cause(EmbeddingErrorKind::InternalError, error)
        }
    }
}

/// Converts a rejected storage request to an invalid embedding response.
///
/// # Arguments
///
/// * `cause` — Storage failure whose kind selects the embedding classification.
fn map_storage_error_to_embedding_invalid_response_error(cause: StorageError) -> EmbeddingError {
    if cause.get_kind() == StorageErrorKind::InvalidRequest {
        EmbeddingError::new_with_cause(EmbeddingErrorKind::InvalidResponse, cause)
    } else {
        EmbeddingError::new_with_cause(EmbeddingErrorKind::InternalError, cause)
    }
}

#[cfg(test)]
#[path = "embedding_drain_test.rs"]
mod tests;
