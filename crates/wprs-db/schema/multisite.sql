-- Ported from wp-admin/includes/schema.php::wp_get_db_schema, multisite global tables.
-- Pinned db_version 64486. No engine override: WordPress uses the server default.
CREATE TABLE `{prefix}blogs` (
 blog_id bigint(20) unsigned NOT NULL auto_increment,
 site_id bigint(20) unsigned NOT NULL default '0',
 domain varchar(200) NOT NULL default '',
 path varchar(100) NOT NULL default '',
 registered datetime NOT NULL default '0000-00-00 00:00:00',
 last_updated datetime NOT NULL default '0000-00-00 00:00:00',
 public tinyint(2) NOT NULL default '1',
 archived tinyint(2) NOT NULL default '0',
 mature tinyint(2) NOT NULL default '0',
 spam tinyint(2) NOT NULL default '0',
 deleted tinyint(2) NOT NULL default '0',
 lang_id int(11) NOT NULL default '0',
 PRIMARY KEY (blog_id),
 KEY domain (domain(50),path(5)),
 KEY lang_id (lang_id)
) {charset_collate};
CREATE TABLE `{prefix}blogmeta` (
 meta_id bigint(20) unsigned NOT NULL auto_increment,
 blog_id bigint(20) unsigned NOT NULL default '0',
 meta_key varchar(255) default NULL,
 meta_value longtext,
 PRIMARY KEY (meta_id),
 KEY meta_key (meta_key(191)),
 KEY blog_id (blog_id)
) {charset_collate};
CREATE TABLE `{prefix}registration_log` (
 ID bigint(20) unsigned NOT NULL auto_increment,
 email varchar(255) NOT NULL default '',
 IP varchar(30) NOT NULL default '',
 blog_id bigint(20) unsigned NOT NULL default '0',
 date_registered datetime NOT NULL default '0000-00-00 00:00:00',
 PRIMARY KEY (ID),
 KEY IP (IP)
) {charset_collate};
CREATE TABLE `{prefix}site` (
 id bigint(20) unsigned NOT NULL auto_increment,
 domain varchar(200) NOT NULL default '',
 path varchar(100) NOT NULL default '',
 PRIMARY KEY (id),
 KEY domain (domain(140),path(51))
) {charset_collate};
CREATE TABLE `{prefix}sitemeta` (
 meta_id bigint(20) unsigned NOT NULL auto_increment,
 site_id bigint(20) unsigned NOT NULL default '0',
 meta_key varchar(255) default NULL,
 meta_value longtext,
 PRIMARY KEY (meta_id),
 KEY meta_key (meta_key(191)),
 KEY site_id (site_id)
) {charset_collate};
CREATE TABLE `{prefix}signups` (
 signup_id bigint(20) unsigned NOT NULL auto_increment,
 domain varchar(200) NOT NULL default '',
 path varchar(100) NOT NULL default '',
 title longtext NOT NULL,
 user_login varchar(60) NOT NULL default '',
 user_email varchar(100) NOT NULL default '',
 registered datetime NOT NULL default '0000-00-00 00:00:00',
 activated datetime NOT NULL default '0000-00-00 00:00:00',
 active tinyint(1) NOT NULL default '0',
 activation_key varchar(50) NOT NULL default '',
 meta longtext,
 PRIMARY KEY (signup_id),
 KEY activation_key (activation_key),
 KEY user_email (user_email),
 KEY user_login_email (user_login,user_email),
 KEY domain_path (domain(140),path(51))
) {charset_collate};
