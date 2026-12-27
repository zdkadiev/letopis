use super::utils::map_error_to_config_read_command_error;
use super::{
    CommandError, CommandErrorKind, CommandResult, ConfigReader, Configuration, EmbeddingError,
    EmbeddingErrorKind, EmbeddingProvider, EmbeddingResult, FileReader,
};
use crate::service::FileResult;
use crate::utils::{CONFIG_PATH, SERVICE_DIRECTORY};
use std::fmt;
use std::path::Path;

const INVALID_CONFIG: &str = "invalid embedding configuration";
const MIGRATION_REQUIRED: &str = "embedding configuration requires migration";

/// Observes the current validated embedding configuration without changing state.
pub(crate) struct ConfigurationService<'a> {
    file_reader: &'a dyn FileReader,
    provider: &'a dyn EmbeddingProvider,
}

impl<'a> ConfigurationService<'a> {
    pub(crate) fn new(
        file_reader: &'a dyn FileReader,
        provider: &'a dyn EmbeddingProvider,
    ) -> Self {
        Self {
            file_reader,
            provider,
        }
    }
}

impl fmt::Debug for ConfigurationService<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigurationService")
            .finish_non_exhaustive()
    }
}

impl ConfigReader for ConfigurationService<'_> {
    fn get_config(&self) -> CommandResult<Option<Configuration>> {
        let Some(bytes) = self
            .get_config_bytes()
            .map_err(map_error_to_config_read_command_error)?
        else {
            return Ok(None);
        };
        let configuration =
            Configuration::parse(&bytes).map_err(map_configuration_error_to_command_error)?;
        self.validate_configuration(&configuration)
            .map_err(map_configuration_error_to_command_error)?;
        Ok(Some(configuration))
    }
}

impl ConfigurationService<'_> {
    fn get_config_bytes(&self) -> FileResult<Option<Vec<u8>>> {
        super::utils::retry_changed_file_observation(|| {
            self.file_reader
                .directory_get_by_path(Path::new(SERVICE_DIRECTORY))?;
            self.file_reader
                .file_get_bytes_by_path(Path::new(CONFIG_PATH))
        })
    }

    fn validate_configuration(&self, configuration: &Configuration) -> EmbeddingResult<()> {
        let Some(config) = configuration.get_embedding_config() else {
            return Ok(());
        };
        self.provider.config_validate(config)
    }
}

pub(crate) fn map_configuration_error_to_command_error(cause: EmbeddingError) -> CommandError {
    let message = if cause.get_kind() == EmbeddingErrorKind::MigrationRequired {
        MIGRATION_REQUIRED
    } else {
        INVALID_CONFIG
    };
    CommandError::new_with_cause(CommandErrorKind::EmbeddingFailed, message, cause)
}

#[cfg(test)]
#[path = "configuration_test.rs"]
mod tests;
