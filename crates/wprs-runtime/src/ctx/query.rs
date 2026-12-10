use crate::*;

impl wprs_query::QueryContext for Ctx {
    fn registered_post_types(&mut self) -> Vec<&'static wprs_model::registry::PostType> {
        ctx::sdk::registered_post_types(self)
    }
    fn registered_post_statuses(&mut self) -> Vec<&'static wprs_model::registry::PostStatus> {
        ctx::sdk::registered_post_statuses(self)
    }
    fn rewrite_cache(&mut self) -> Option<&mut wprs_query::rewrite::RewriteCache> {
        Some(&mut self.rewrite_cache)
    }
    fn query_column(&mut self, sql: &str) -> Result<Vec<Vec<u8>>, wprs_query::QueryError> {
        let sql_mask = if !self.connection.is_dirty_session() && self.cache.shared_active() {
            wprs_cache::SqlDepMask::from_readonly_select(sql)
        } else {
            None
        };
        if let Some(mask) = sql_mask
            && let Some(cached) = self.cache.get_sql_column(sql, mask)
        {
            return Ok(cached);
        }
        let stamp = sql_mask.and_then(|mask| self.cache.dep_stamp(mask));
        let result = self
            .database
            .query_column(&mut self.connection, sql)
            .map_err(|_| wprs_query::QueryError::Database)?;
        if let Some(expected) = stamp {
            if !self.connection.is_dirty_session() {
                self.cache
                    .set_sql_column(sql.to_owned(), result.clone(), expected);
            }
        } else {
            wprs_query::cache::invalidate_sql_write(&mut self.cache, sql);
        }
        Ok(result)
    }
    fn query_rows(&mut self, sql: &str) -> Result<Vec<wprs_query::Row>, wprs_query::QueryError> {
        let sql_mask = if !self.connection.is_dirty_session() && self.cache.shared_active() {
            wprs_cache::SqlDepMask::from_readonly_select(sql)
        } else {
            None
        };
        if let Some(mask) = sql_mask
            && let Some(cached) = self.cache.get_sql_rows(sql, mask)
        {
            return Ok(cached);
        }
        let stamp = sql_mask.and_then(|mask| self.cache.dep_stamp(mask));
        let result = self
            .database
            .query_rows(&mut self.connection, sql)
            .map_err(|_| wprs_query::QueryError::Database)?;
        if let Some(expected) = stamp {
            if !self.connection.is_dirty_session() {
                self.cache
                    .set_sql_rows(sql.to_owned(), result.clone(), expected);
            }
        } else {
            wprs_query::cache::invalidate_sql_write(&mut self.cache, sql);
        }
        Ok(result)
    }
    fn query_execute(&mut self, sql: &str) -> Result<u64, wprs_query::QueryError> {
        let affected = self
            .database
            .execute(&mut self.connection, sql)
            .map_err(|_| wprs_query::QueryError::Database)?;
        wprs_query::cache::invalidate_sql_write(&mut self.cache, sql);
        Ok(affected)
    }
    fn query_insert_row(
        &mut self,
        table: &str,
        fields: &[(&str, wprs_db::Field)],
    ) -> Result<u64, wprs_query::QueryError> {
        let id = self
            .database
            .insert_row(&mut self.connection, table, fields)
            .map_err(|_| wprs_query::QueryError::Database)?;
        wprs_query::cache::invalidate_table_write(&mut self.cache, table);
        Ok(id)
    }
    fn term_count_state(&mut self) -> Option<&mut wprs_query::term_writes::TermCountState> {
        Some(
            wprs_theme::ThemeContext::theme_state(self)
                .features
                .get_mut::<wprs_query::term_writes::TermCountState>(),
        )
    }
    fn table_prefix(&self) -> String {
        self.database.prefix().to_string()
    }
    fn base_prefix(&self) -> String {
        self.database.base_prefix().to_string()
    }
    fn query_can(
        &mut self,
        cap: &str,
        args: &[wprs_php::Value],
    ) -> Result<bool, wprs_query::QueryError> {
        wprs_auth::capabilities::current_user_can(self, cap.as_bytes(), args)
            .map_err(|_| wprs_query::QueryError::Unsupported("query capability check"))
    }
    fn current_user_id(&self) -> u64 {
        self.current_user
    }
    fn query_time(&self) -> Result<i64, wprs_query::QueryError> {
        wprs_options::transients::TransientContext::unix_time(self)
            .map_err(wprs_query::QueryError::Option)
    }
    fn query_current_time(&mut self) -> Result<Vec<u8>, wprs_query::QueryError> {
        wprs_theme::date::current_time_mysql(self, false)
            .map(String::into_bytes)
            .map_err(|_| wprs_query::QueryError::Unsupported("site time zone for previews"))
    }
    fn show_post_preview(&self) -> bool {
        self.show_post_preview
    }
    fn activate_preview_meta(&mut self) {
        self.preview_meta_active = true;
    }
    fn preview_meta_active(&self) -> bool {
        self.preview_meta_active
    }
}
