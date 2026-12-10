use crate::*;

impl wprs_options::OptionsContext for Ctx {
    fn cache(&mut self) -> &mut wprs_cache::ObjectCache {
        &mut self.cache
    }
    fn option_flags(&self) -> wprs_options::Flags {
        wprs_options::Flags {
            installing: self.installing,
            multisite: self.is_multisite,
            ..Default::default()
        }
    }
    fn network_id(&self) -> i64 {
        self.network_id.max(1)
    }
    fn network_option_value(
        &mut self,
        network_id: i64,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_options::OptionError> {
        match self
            .database
            .sitemeta_value(&mut self.connection, network_id, name)
        {
            Ok(value) => Ok(value),
            Err(_) if self.installing => Ok(None),
            Err(_) => Err(wprs_options::OptionError::Database),
        }
    }
    fn network_option_rows_named(
        &mut self,
        network_id: i64,
        names: &[Vec<u8>],
    ) -> Result<wprs_options::Rows, wprs_options::OptionError> {
        self.database
            .sitemeta_rows_named(&mut self.connection, network_id, names)
            .map_err(|_| wprs_options::OptionError::Database)
    }
    fn option_rows(
        &mut self,
        autoload: Option<&[Vec<u8>]>,
    ) -> Result<wprs_options::Rows, wprs_options::OptionError> {
        let can_cache = self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session();
        if can_cache
            && let Some(cached) = self.runtime_cache.get_option_rows(self.blog_id, autoload)
        {
            return Ok((*cached).clone());
        }
        let epoch = self.runtime_cache.options_gen();
        let rows = self
            .database
            .option_rows(&mut self.connection, autoload)
            .map_err(|_| wprs_options::OptionError::Database)?;
        if can_cache && !self.connection.is_dirty_session() {
            self.runtime_cache
                .set_option_rows(self.blog_id, epoch, autoload, rows.clone());
        }
        Ok(rows)
    }
    fn option_rows_named(
        &mut self,
        names: &[Vec<u8>],
    ) -> Result<wprs_options::Rows, wprs_options::OptionError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let can_cache = self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session();
        if !can_cache {
            return self
                .database
                .option_rows_named(&mut self.connection, names)
                .map_err(|_| wprs_options::OptionError::Database);
        }
        let epoch = self.runtime_cache.options_gen();
        let (mut found, missing) =
            self.runtime_cache
                .get_option_values_batch(self.blog_id, epoch, names);
        if missing.is_empty() {
            return Ok(found);
        }
        let db_rows = self
            .database
            .option_rows_named(&mut self.connection, &missing)
            .map_err(|_| wprs_options::OptionError::Database)?;
        if !self.connection.is_dirty_session() {
            if self.runtime_cache.options_gen() != epoch {
                // Concurrent option write landed between cached read and DB query;
                // fall back to a fresh snapshot of all requested names.
                return self
                    .database
                    .option_rows_named(&mut self.connection, names)
                    .map_err(|_| wprs_options::OptionError::Database);
            }
            self.runtime_cache
                .set_option_values_batch(self.blog_id, epoch, &missing, &db_rows);
        }
        found.extend(db_rows);
        Ok(found)
    }
    fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, wprs_options::OptionError> {
        let can_cache = self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session();
        if can_cache && let Some(cached) = self.runtime_cache.get_option_value(self.blog_id, name) {
            return Ok(cached);
        }
        let epoch = self.runtime_cache.options_gen();
        match self.database.option_value(&mut self.connection, name) {
            Ok(value) => {
                if can_cache && !self.connection.is_dirty_session() {
                    self.runtime_cache
                        .set_option_value(self.blog_id, epoch, name, value.clone());
                }
                Ok(value)
            }
            // get_option() suppresses database errors while installing: the
            // options table of an empty database does not exist yet.
            Err(_) if self.installing => Ok(None),
            Err(_) => Err(wprs_options::OptionError::Database),
        }
    }
    fn shared_decoded_alloptions(
        &mut self,
    ) -> Option<std::sync::Arc<wprs_options::DecodedAllOptions>> {
        if !self.runtime_cache.options_cache_enabled()
            || self.installing
            || self.local_option_writes
            || self.connection.is_dirty_session()
        {
            return None;
        }
        self.runtime_cache.get_decoded_alloptions(self.blog_id)
    }
    fn store_shared_decoded_alloptions(
        &mut self,
        decoded: std::sync::Arc<wprs_options::DecodedAllOptions>,
    ) {
        if !self.runtime_cache.options_cache_enabled()
            || self.installing
            || self.local_option_writes
            || self.connection.is_dirty_session()
        {
            return;
        }
        let epoch = self.runtime_cache.options_gen();
        self.runtime_cache
            .set_decoded_alloptions(self.blog_id, epoch, decoded);
    }
    fn has_shared_decoded_alloptions_cache(&self) -> bool {
        self.runtime_cache.options_cache_enabled()
            && !self.installing
            && !self.local_option_writes
            && !self.connection.is_dirty_session()
    }
}

impl wprs_options::OptionsWriteContext for Ctx {
    fn autoload_candidates(
        &mut self,
        on: &[Vec<u8>],
        off: &[Vec<u8>],
    ) -> Result<Vec<Vec<u8>>, wprs_options::OptionError> {
        self.database
            .autoload_candidates(&mut self.connection, on, off)
            .map_err(|_| wprs_options::OptionError::Database)
    }
    fn set_autoload_rows(
        &mut self,
        names: &[Vec<u8>],
        mode: &[u8],
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .set_autoload_rows(&mut self.connection, names, mode)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }

    fn update_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        autoload: Option<&[u8]>,
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .update_option_row(&mut self.connection, name, value, autoload)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }

    fn insert_option_row(
        &mut self,
        name: &[u8],
        value: &[u8],
        autoload: &[u8],
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .insert_option_row(&mut self.connection, name, value, autoload)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }

    fn option_autoload(
        &mut self,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_options::OptionError> {
        self.database
            .option_autoload(&mut self.connection, name)
            .map_err(|_| wprs_options::OptionError::Database)
    }
    fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .delete_option_row(&mut self.connection, name)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }
    fn insert_network_option_row(
        &mut self,
        network_id: i64,
        name: &[u8],
        value: &[u8],
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .insert_sitemeta_row(&mut self.connection, network_id, name, value)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }
    fn update_network_option_row(
        &mut self,
        network_id: i64,
        name: &[u8],
        value: &[u8],
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .update_sitemeta_row(&mut self.connection, network_id, name, value)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }
    fn delete_network_option_row(
        &mut self,
        network_id: i64,
        name: &[u8],
    ) -> Result<bool, wprs_options::OptionError> {
        let res = self
            .database
            .delete_sitemeta_row(&mut self.connection, network_id, name)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(res)
    }
}

impl wprs_options::transients::TransientCleanupContext for Ctx {
    fn delete_expired_rows(
        &mut self,
        site: bool,
        before: i64,
    ) -> Result<(), wprs_options::OptionError> {
        self.database
            .delete_expired_transient_rows(&mut self.connection, site, before)
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(())
    }
    fn delete_expired_sitemeta_rows(
        &mut self,
        before: i64,
    ) -> Result<(), wprs_options::OptionError> {
        if self.blog_id != 1 {
            return Ok(());
        }
        self.database
            .delete_expired_sitemeta_transients(
                &mut self.connection,
                self.network_id.max(1),
                before,
            )
            .map_err(|_| wprs_options::OptionError::Database)?;
        self.local_option_writes = true;
        self.runtime_cache.bump_options();
        Ok(())
    }
}

impl wprs_options::transients::TransientContext for Ctx {
    fn unix_time(&self) -> Result<i64, wprs_options::OptionError> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let seconds = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(duration) => i128::from(duration.as_secs()),
            Err(error) => {
                let duration = error.duration();
                -i128::from(duration.as_secs()) - i128::from(duration.subsec_nanos() != 0)
            }
        };
        i64::try_from(seconds).map_err(|_| wprs_options::OptionError::Clock)
    }
}
