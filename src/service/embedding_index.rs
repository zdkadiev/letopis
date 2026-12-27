use super::{
    CacheDatabase, Clock, CommandError, CommandErrorKind, CommandResult, ConfigState,
    Configuration, DrainOutcome, Embedder, EmbeddingConfig, EmbeddingError, EmbeddingErrorKind,
    EmbeddingExecutor, EmbeddingProvider, EmbeddingReadiness, EmbeddingResult, EmbeddingService,
    FileLocker, FileReader, MarkdownCodec, QueryEmbedding, QueryEmbeddingGroup,
    QueryEmbeddingGroupError, QueryEmbeddingRequest, QueryEncoder, QueryError, QueryOutcome,
    SearchEmbeddings, TransactionRequirement, VectorDatabase, VectorOutcome,
    embedding_drain::EmbeddingDrainService,
    utils::{
        QueryPool, get_embedding_dimensions, map_error_to_embedding_internal_error,
        map_file_error_to_embedding_error, map_storage_transaction_error_to_embedding_error,
    },
};
use crate::domain::Sha256;
use crate::utils::{CONFIG_PATH, SERVICE_DIRECTORY};
use std::{num::NonZeroUsize, path::Path, rc::Rc, sync::Arc};

const QUERY_PARALLELISM: usize = 2;

/// Coordinates model identity, transaction scopes and query diagnostics on the calling thread.
#[derive(Debug)]
pub(crate) struct EmbeddingIndexService<C, V, F, M, P> {
    // Drop the read-only cache attachment before the final writable cache owner.
    vector_database: Rc<V>,
    cache: Rc<C>,
    file_reader: F,
    markdown: M,
    inference: Arc<EmbeddingService<P>>,
    clock: Arc<dyn Clock + Send + Sync>,
}

impl<
    C: CacheDatabase,
    V: VectorDatabase,
    F: FileReader + FileLocker,
    M: MarkdownCodec,
    P: EmbeddingProvider + Send + Sync + 'static,
> EmbeddingIndexService<C, V, F, M, P>
{
    pub(crate) fn new(
        cache: Rc<C>,
        vector_database: Rc<V>,
        file_reader: F,
        markdown: M,
        inference: Arc<EmbeddingService<P>>,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> Self {
        Self {
            vector_database,
            cache,
            file_reader,
            markdown,
            inference,
            clock,
        }
    }

    fn get_drain(&self) -> EmbeddingDrainService<'_, C, V, F, P> {
        EmbeddingDrainService {
            vector_database: &self.vector_database,
            cache: &self.cache,
            file_reader: &self.file_reader,
            markdown: &self.markdown,
            inference: &self.inference,
            clock: self.clock.as_ref(),
        }
    }

    fn is_query_model_current(&self, config: &EmbeddingConfig) -> EmbeddingResult<bool> {
        self.verify_query_scope()?;
        if self.inference.validate_configuration(config).is_err() {
            return Ok(false);
        }
        Ok(matches!(
            get_embedding_dimensions(self.vector_database.as_ref(), config)?,
            VectorOutcome::Current(_)
        ))
    }

    fn build_query_encoder(
        &self,
        config: &EmbeddingConfig,
        dimensions: Option<NonZeroUsize>,
    ) -> Arc<QueryEncoder> {
        let inference = Arc::clone(&self.inference);
        let clock = Arc::clone(&self.clock);
        let config = config.clone();
        Arc::new(move |text| {
            let error = match inference.compute_vector(&config, text, dimensions) {
                Ok(vector) => return QueryOutcome::Vector(vector),
                Err(error) => error,
            };
            match build_query_error(clock.clock_get_time_secs(), &error) {
                Ok(failure) => QueryOutcome::ProviderFailure(failure),
                Err(cause) => QueryOutcome::Interrupted(cause),
            }
        })
    }

    fn verify_query_scope(&self) -> EmbeddingResult<()> {
        self.cache
            .verify_transaction_scope(TransactionRequirement::ReadOnly)
            .map_err(map_error_to_embedding_internal_error)?;
        self.vector_database
            .verify_transaction_scope(TransactionRequirement::Inactive)
            .map_err(map_error_to_embedding_internal_error)
    }

    fn verify_drain_scope(&self) -> EmbeddingResult<()> {
        self.cache
            .verify_transaction_scope(TransactionRequirement::Inactive)
            .map_err(map_error_to_embedding_internal_error)?;
        self.vector_database
            .verify_transaction_scope(TransactionRequirement::Inactive)
            .map_err(map_error_to_embedding_internal_error)
    }

    fn get_configuration_by_file(&self) -> EmbeddingResult<Option<Configuration>> {
        self.file_reader
            .directory_get_by_path(Path::new(SERVICE_DIRECTORY))
            .map_err(map_error_to_embedding_internal_error)?;
        let bytes = self
            .file_reader
            .file_get_bytes_by_path(Path::new(CONFIG_PATH));
        // A directory replacement remains infrastructure failure even if the read also failed.
        self.file_reader
            .directory_get_by_path(Path::new(SERVICE_DIRECTORY))
            .map_err(map_error_to_embedding_internal_error)?;
        bytes
            .map_err(map_file_error_to_embedding_error)?
            .map(|bytes| Configuration::parse(&bytes))
            .transpose()
    }

    fn validate_configuration(&self, configuration: &Configuration) -> EmbeddingResult<()> {
        let Some(config) = configuration.get_embedding_config() else {
            return Ok(());
        };
        self.inference.validate_configuration(config)
    }
}

impl<
    C: CacheDatabase,
    V: VectorDatabase,
    F: FileReader + FileLocker,
    M: MarkdownCodec,
    P: EmbeddingProvider + Send + Sync + 'static,
> EmbeddingExecutor for EmbeddingIndexService<C, V, F, M, P>
{
    fn is_work_available(&mut self) -> CommandResult<bool> {
        let ConfigState::Ready(config) = self
            .get_configuration()
            .map_err(map_embedding_error_to_command_error)?
        else {
            return Ok(false);
        };
        let next = self
            .cache
            .with_read_tx(|| {
                self.cache
                    .nodes_get_by_kind_and_search_hash_and_attempts_and_uri(
                        &config.get_identity(),
                        config.get_max_attempts(),
                        None,
                    )
            })
            .map_err(map_storage_transaction_error_to_embedding_error)
            .map_err(map_embedding_error_to_command_error)?;
        Ok(matches!(next, VectorOutcome::Current(Some(_))))
    }

    fn drain(&mut self) -> CommandResult<()> {
        match Embedder::drain(self).map_err(map_embedding_error_to_command_error)? {
            DrainOutcome::Complete
            | DrainOutcome::AlreadyRunning
            | DrainOutcome::Unavailable
            | DrainOutcome::ConfigChanged => Ok(()),
        }
    }
}

impl<
    C: CacheDatabase,
    V: VectorDatabase,
    F: FileReader + FileLocker,
    M: MarkdownCodec,
    P: EmbeddingProvider + Send + Sync + 'static,
> EmbeddingReadiness for EmbeddingIndexService<C, V, F, M, P>
{
    fn prepare_model(&mut self) -> EmbeddingResult<ConfigState> {
        let observed = self
            .cache
            .with_read_tx(|| self.cache.meta_get_by_id())
            .map_err(map_storage_transaction_error_to_embedding_error)?;
        #[cfg(test)]
        tests::reach_checkpoint("observed");
        let configuration = match self.get_configuration_by_file() {
            Ok(None) => return Ok(ConfigState::Missing),
            Err(error) => return Ok(ConfigState::Invalid(error.get_kind())),
            Ok(Some(configuration)) => {
                if let Err(error) = self.validate_configuration(&configuration) {
                    return Ok(ConfigState::Invalid(error.get_kind()));
                }
                configuration
            }
        };
        if !configuration.is_enabled() {
            return Ok(ConfigState::Disabled);
        }
        let Some(config) = configuration.into_embedding_config() else {
            return Ok(ConfigState::Disabled);
        };
        #[cfg(test)]
        tests::reach_checkpoint("configuration");
        match self
            .vector_database
            .reset_vectors(observed.as_ref(), &config.get_identity())
            .map_err(map_error_to_embedding_internal_error)?
        {
            VectorOutcome::Current(_) => Ok(ConfigState::Ready(config)),
            VectorOutcome::ConfigChanged => Ok(ConfigState::Changed),
        }
    }
}

impl<
    C: CacheDatabase,
    V: VectorDatabase,
    F: FileReader + FileLocker,
    M: MarkdownCodec,
    P: EmbeddingProvider + Send + Sync + 'static,
> Embedder for EmbeddingIndexService<C, V, F, M, P>
{
    fn get_configuration(&mut self) -> EmbeddingResult<ConfigState> {
        self.prepare_model()
    }

    fn drain(&mut self) -> EmbeddingResult<DrainOutcome> {
        self.verify_drain_scope()?;
        match self.prepare_model()? {
            ConfigState::Ready(config) => self.get_drain().drain(&config),
            ConfigState::Changed => Ok(DrainOutcome::ConfigChanged),
            ConfigState::Missing | ConfigState::Invalid(_) | ConfigState::Disabled => {
                Ok(DrainOutcome::Unavailable)
            }
        }
    }

    fn embed_query(&mut self, text: &str) -> EmbeddingResult<QueryEmbedding> {
        self.verify_query_scope()?;
        let ConfigState::Ready(config) = self.get_configuration()? else {
            return Ok(QueryEmbedding::Unavailable);
        };
        let VectorOutcome::Current(dimensions) =
            get_embedding_dimensions(self.vector_database.as_ref(), &config)?
        else {
            return Ok(QueryEmbedding::Unavailable);
        };
        self.embed_query_with_config(QueryEmbeddingRequest {
            text,
            config: &config,
            dimensions,
        })
    }

    fn embed_query_with_config(
        &mut self,
        request: QueryEmbeddingRequest<'_>,
    ) -> EmbeddingResult<QueryEmbedding> {
        let identity = request.config.get_identity();
        let group = self.embed_query_group(request.config, request.dimensions, &[request.text]);
        let group = match group {
            Ok(group) => group,
            Err(error) => {
                if let Some(failure) = &error.last_error {
                    let _ = SearchEmbeddings::publish_query_result(self, &identity, Some(failure));
                }
                return Err(error.cause);
            }
        };
        let QueryEmbeddingGroup::Ready {
            embeddings,
            last_error,
        } = group
        else {
            return Ok(QueryEmbedding::Unavailable);
        };
        let Ok([embedding]) = <[_; 1]>::try_from(embeddings) else {
            return Err(EmbeddingError::new(EmbeddingErrorKind::InternalError));
        };
        let outcome = SearchEmbeddings::publish_query_result(self, &identity, last_error.as_ref())?;
        match outcome {
            VectorOutcome::Current(()) => Ok(embedding),
            VectorOutcome::ConfigChanged => Ok(QueryEmbedding::Unavailable),
        }
    }

    fn get_query_parallelism(&self) -> NonZeroUsize {
        SearchEmbeddings::get_query_parallelism(self)
    }

    fn embed_query_group(
        &mut self,
        config: &EmbeddingConfig,
        dimensions: Option<NonZeroUsize>,
        texts: &[&str],
    ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
        if !self.is_query_model_current(config)? {
            return Ok(QueryEmbeddingGroup::Unavailable);
        }
        let encode = self.build_query_encoder(config, dimensions);
        let outcomes = match texts {
            [] => Vec::new(),
            [text] => vec![encode(text)],
            _ => {
                let width = SearchEmbeddings::get_query_parallelism(self)
                    .get()
                    .min(texts.len());
                let pool = QueryPool::new(width).map_err(map_error_to_embedding_internal_error)?;
                let mut tasks = Vec::with_capacity(texts.len());
                for text in texts {
                    let encode = Arc::clone(&encode);
                    let text = (*text).to_owned();
                    tasks.push(move || encode(&text));
                }
                pool.run(tasks)
            }
        };
        self.build_query_group(config, outcomes)
    }

    fn publish_query_result(
        &mut self,
        identity: &Sha256,
        failure: Option<&QueryError>,
    ) -> EmbeddingResult<VectorOutcome<()>> {
        SearchEmbeddings::publish_query_result(self, identity, failure)
    }
}

impl<
    C: CacheDatabase,
    V: VectorDatabase,
    F: FileReader + FileLocker,
    M: MarkdownCodec,
    P: EmbeddingProvider + Send + Sync + 'static,
> SearchEmbeddings for EmbeddingIndexService<C, V, F, M, P>
{
    fn get_query_parallelism(&self) -> NonZeroUsize {
        NonZeroUsize::new(QUERY_PARALLELISM).unwrap_or(NonZeroUsize::MIN)
    }

    fn publish_query_result(
        &mut self,
        identity: &Sha256,
        failure: Option<&QueryError>,
    ) -> EmbeddingResult<VectorOutcome<()>> {
        self.verify_query_scope()?;
        self.vector_database
            .with_write_tx(identity, || match failure {
                Some(failure) => self
                    .vector_database
                    .query_error_upsert_by_id(failure.at, &failure.error),
                None => self.vector_database.query_error_delete_by_id(),
            })
            .map_err(map_storage_transaction_error_to_embedding_error)
    }

    fn prepare_query_group(
        &mut self,
        config: &EmbeddingConfig,
        dimensions: NonZeroUsize,
    ) -> EmbeddingResult<Option<Arc<QueryEncoder>>> {
        if !self.is_query_model_current(config)? {
            return Ok(None);
        }
        Ok(Some(self.build_query_encoder(config, Some(dimensions))))
    }

    fn build_query_group(
        &self,
        config: &EmbeddingConfig,
        outcomes: Vec<QueryOutcome>,
    ) -> Result<QueryEmbeddingGroup, QueryEmbeddingGroupError> {
        let identity = config.get_identity();
        let mut embeddings = Vec::with_capacity(outcomes.len());
        let mut last_error = None;
        let mut interruption = None;
        for outcome in outcomes {
            match outcome {
                QueryOutcome::Vector(vector) => {
                    embeddings.push(QueryEmbedding::Available { identity, vector });
                }
                QueryOutcome::ProviderFailure(failure) => {
                    last_error = Some(failure);
                    embeddings.push(QueryEmbedding::Unavailable);
                }
                QueryOutcome::Interrupted(error) => {
                    // Other workers may already have timestamped a later provider failure.
                    interruption.get_or_insert(error);
                }
            }
        }
        if let Some(cause) = interruption {
            return Err(QueryEmbeddingGroupError { cause, last_error });
        }
        let current = match get_embedding_dimensions(self.vector_database.as_ref(), config) {
            Ok(VectorOutcome::Current(current)) => current,
            Ok(VectorOutcome::ConfigChanged) => return Ok(QueryEmbeddingGroup::Unavailable),
            Err(cause) => return Err(QueryEmbeddingGroupError { cause, last_error }),
        };
        // A newly established dimension can invalidate an earlier successful response.
        // Only a later position may replace an already timestamped failure.
        let last_failure = embeddings
            .iter()
            .rposition(|embedding| matches!(embedding, QueryEmbedding::Unavailable));
        for (index, embedding) in embeddings.iter_mut().enumerate() {
            let QueryEmbedding::Available { vector, .. } = embedding else {
                continue;
            };
            if current.is_none_or(|size| vector.len() == size.get()) {
                continue;
            }
            if last_failure.is_none_or(|position| index > position) {
                let error = EmbeddingError::new(EmbeddingErrorKind::InvalidResponse);
                last_error = match build_query_error(self.clock.clock_get_time_secs(), &error) {
                    Ok(failure) => Some(failure),
                    Err(cause) => return Err(QueryEmbeddingGroupError { cause, last_error }),
                };
            }
            *embedding = QueryEmbedding::Unavailable;
        }
        Ok(QueryEmbeddingGroup::Ready {
            embeddings,
            last_error,
        })
    }
}

fn build_query_error(
    at: std::io::Result<u64>,
    error: &EmbeddingError,
) -> EmbeddingResult<QueryError> {
    Ok(QueryError {
        at: at.map_err(map_error_to_embedding_internal_error)?,
        error: error.to_string(),
    })
}

fn map_embedding_error_to_command_error(error: EmbeddingError) -> CommandError {
    let kind = if error.get_kind() == EmbeddingErrorKind::InternalError {
        CommandErrorKind::InternalError
    } else {
        CommandErrorKind::EmbeddingFailed
    };
    CommandError::new_with_cause(kind, "embedding operation failed", error)
}

#[cfg(test)]
#[path = "embedding_index_test.rs"]
pub(super) mod tests;
