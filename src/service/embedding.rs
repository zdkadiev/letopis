use super::{
    EmbeddingConfig, EmbeddingError, EmbeddingErrorKind, EmbeddingProvider, EmbeddingResult,
};
use std::num::NonZeroUsize;

/// Computes one validated vector for a query or a document without touching storage.
#[derive(Debug)]
pub(crate) struct EmbeddingService<P> {
    pub(super) provider: P,
}

impl<P: EmbeddingProvider> EmbeddingService<P> {
    pub(crate) fn new(provider: P) -> Self {
        Self { provider }
    }

    pub(super) fn validate_configuration(&self, config: &EmbeddingConfig) -> EmbeddingResult<()> {
        self.provider.config_validate(config)
    }

    pub(super) fn compute_vector(
        &self,
        config: &EmbeddingConfig,
        text: &str,
        dimensions: Option<NonZeroUsize>,
    ) -> EmbeddingResult<Vec<f32>> {
        let requested = config.get_dimensions_by_parameters().or(dimensions);
        let vectors = self
            .provider
            .vectors_compute_by_texts(config, &[text], requested)?;
        let Ok([vector]) = <[_; 1]>::try_from(vectors) else {
            return Err(EmbeddingError::new(EmbeddingErrorKind::InvalidResponse));
        };
        if vector.is_empty()
            || vector.iter().any(|component| !component.is_finite())
            || requested.is_some_and(|size| vector.len() != size.get())
            || dimensions.is_some_and(|size| vector.len() != size.get())
        {
            return Err(EmbeddingError::new(EmbeddingErrorKind::InvalidResponse));
        }
        Ok(vector)
    }
}
