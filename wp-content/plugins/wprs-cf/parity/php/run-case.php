<?php
/**
 * SCF parity oracle: run one case file against the PHP reference site and
 * print the golden JSON (results of each step plus a database snapshot).
 *
 * Usage: php run-case.php <wp-root> <case.json>
 *        php run-case.php <wp-root> --base     (export the base fixture)
 *
 * Every case runs inside a transaction that is rolled back, after the
 * AUTO_INCREMENT counters are reset, so post, meta and term IDs are the same
 * on every run and match the Rust replay, which seeds the same base fixture.
 */

$wp_root = rtrim( $argv[1] ?? '', '/' );
$arg     = $argv[2] ?? '';
if ( '' === $wp_root || '' === $arg ) {
	fwrite( STDERR, "usage: php run-case.php <wp-root> <case.json|--base>\n" );
	exit( 2 );
}

$_SERVER['HTTP_HOST']   = '127.0.0.1:8093';
$_SERVER['REQUEST_URI'] = '/';
$_SERVER['SERVER_NAME'] = '127.0.0.1';
define( 'WP_USE_THEMES', false );
require $wp_root . '/wp-load.php';

global $wpdb;

const SCF_PARITY_TABLES = array(
	'posts'              => 'ID',
	'postmeta'           => 'meta_id',
	'terms'              => 'term_id',
	'term_taxonomy'      => 'term_taxonomy_id',
	'termmeta'           => 'meta_id',
	'users'              => 'ID',
	'usermeta'           => 'umeta_id',
	'comments'           => 'comment_ID',
	'commentmeta'        => 'meta_id',
	'options'            => 'option_id',
	'term_relationships' => null,
);

function scf_parity_max_ids() {
	global $wpdb;
	$max = array();
	foreach ( SCF_PARITY_TABLES as $table => $pk ) {
		if ( $pk ) {
			$max[ $table ] = (int) $wpdb->get_var( "SELECT COALESCE(MAX($pk),0) FROM {$wpdb->prefix}$table" );
		}
	}
	return $max;
}

function scf_parity_reset_auto_increment() {
	global $wpdb;
	foreach ( SCF_PARITY_TABLES as $table => $pk ) {
		if ( $pk ) {
			$wpdb->query( "ALTER TABLE {$wpdb->prefix}$table AUTO_INCREMENT = 1" );
		}
	}
}

/** Export the base fixture the Rust replay seeds before every case. */
function scf_parity_export_base() {
	global $wpdb;
	$out = array();
	foreach ( SCF_PARITY_TABLES as $table => $pk ) {
		$where = '';
		if ( 'options' === $table ) {
			$where = " WHERE option_name NOT LIKE '\\_transient%' AND option_name NOT LIKE '\\_site\\_transient%'";
		}
		$order       = $pk ? " ORDER BY $pk" : '';
		$out[ $table ] = $wpdb->get_results( "SELECT * FROM {$wpdb->prefix}$table$where$order", ARRAY_A );
	}
	return $out;
}

/** Resolve "@name" and "@name.key.sub" references against bound step results. */
function scf_parity_resolve( $value, $bound ) {
	if ( is_string( $value ) && strlen( $value ) > 1 && '@' === $value[0] && '@' !== $value[1] ) {
		$path = explode( '.', substr( $value, 1 ) );
		$name = array_shift( $path );
		if ( ! array_key_exists( $name, $bound ) ) {
			throw new RuntimeException( "unbound reference $value" );
		}
		$cur = $bound[ $name ];
		foreach ( $path as $seg ) {
			if ( is_array( $cur ) && array_key_exists( $seg, $cur ) ) {
				$cur = $cur[ $seg ];
			} elseif ( is_object( $cur ) && isset( $cur->$seg ) ) {
				$cur = $cur->$seg;
			} else {
				throw new RuntimeException( "bad reference path $value" );
			}
		}
		return $cur;
	}
	if ( is_string( $value ) && strlen( $value ) > 1 && '@' === $value[0] ) {
		return substr( $value, 1 ); // "@@x" escapes a literal "@x".
	}
	if ( is_array( $value ) ) {
		foreach ( $value as $k => $v ) {
			$value[ $k ] = scf_parity_resolve( $v, $bound );
		}
	}
	return $value;
}

/**
 * Make results comparable across PHP and Rust: objects become arrays with a
 * "__class" key, and closures or resources become their type name.
 */
function scf_parity_plain( $value ) {
	if ( $value instanceof WP_Post ) {
		$arr = array( '__class' => 'WP_Post' );
		foreach ( array( 'ID', 'post_author', 'post_title', 'post_name', 'post_excerpt', 'post_content', 'post_status', 'post_type', 'post_parent', 'menu_order', 'comment_status', 'ping_status', 'post_mime_type' ) as $k ) {
			$arr[ $k ] = $value->$k;
		}
		return $arr;
	}
	if ( $value instanceof WP_Error ) {
		return array( '__class' => 'WP_Error', 'codes' => $value->get_error_codes(), 'messages' => $value->get_error_messages() );
	}
	if ( is_object( $value ) ) {
		$arr = array( '__class' => get_class( $value ) );
		foreach ( get_object_vars( $value ) as $k => $v ) {
			$arr[ $k ] = scf_parity_plain( $v );
		}
		return $arr;
	}
	if ( is_array( $value ) ) {
		foreach ( $value as $k => $v ) {
			$value[ $k ] = scf_parity_plain( $v );
		}
	}
	if ( is_resource( $value ) ) {
		return '__resource';
	}
	return $value;
}

/** Call a step: a function name, "type:<field-type>-><method>" or "Class::method". */
/**
 * Case fixture: a third-party wp_kses_allowed_html filter keyed on the
 * "acf" context (drops <b> there only). The Rust replay defines the same.
 */
function scf_parity_kses_acf_filter() {
	add_filter(
		'wp_kses_allowed_html',
		function ( $tags, $context ) {
			if ( 'acf' === $context ) {
				unset( $tags['b'] );
			}
			return $tags;
		},
		10,
		2
	);
	return true;
}

function scf_parity_call( $call, $args ) {
	if ( preg_match( '/^type:([a-z_]+)->([a-z_]+)$/', $call, $m ) ) {
		$type = acf_get_field_type( $m[1] );
		if ( ! $type ) {
			throw new RuntimeException( "unknown field type {$m[1]}" );
		}
		return call_user_func_array( array( $type, $m[2] ), $args );
	}
	if ( strpos( $call, '::' ) !== false ) {
		return call_user_func_array( explode( '::', $call, 2 ), $args );
	}
	if ( ! function_exists( $call ) ) {
		throw new RuntimeException( "unknown function $call" );
	}
	return call_user_func_array( $call, $args );
}

function scf_parity_snapshot( $base, $option_prefixes ) {
	global $wpdb;
	$p    = $wpdb->prefix;
	$snap = array();
	$snap['posts'] = $wpdb->get_results(
		$wpdb->prepare(
			"SELECT ID, post_author, post_title, post_name, post_excerpt, post_content, post_status, post_type, post_parent, menu_order, comment_status, ping_status, post_mime_type FROM {$p}posts WHERE ID > %d ORDER BY ID",
			$base['posts']
		),
		ARRAY_A
	);
	$snap['changed_posts'] = $wpdb->get_results(
		$wpdb->prepare(
			"SELECT ID, post_title, post_name, MD5(post_content) AS post_content_md5, post_status, post_type, post_parent, menu_order FROM {$p}posts WHERE ID <= %d ORDER BY ID",
			$base['posts']
		),
		ARRAY_A
	);
	foreach ( array( 'postmeta' => array( 'meta_id', 'post_id' ), 'termmeta' => array( 'meta_id', 'term_id' ), 'usermeta' => array( 'umeta_id', 'user_id' ), 'commentmeta' => array( 'meta_id', 'comment_id' ) ) as $table => $cols ) {
		$snap[ $table ] = $wpdb->get_results(
			$wpdb->prepare( "SELECT {$cols[1]} AS object_id, meta_key, meta_value FROM {$p}$table WHERE {$cols[0]} > %d ORDER BY {$cols[0]}", $base[ $table ] ),
			ARRAY_A
		);
	}
	$snap['terms'] = $wpdb->get_results(
		$wpdb->prepare( "SELECT t.term_id, t.name, t.slug, tt.taxonomy, tt.parent FROM {$p}terms t JOIN {$p}term_taxonomy tt ON tt.term_id = t.term_id WHERE t.term_id > %d ORDER BY t.term_id", $base['terms'] ),
		ARRAY_A
	);
	$like = array();
	foreach ( $option_prefixes as $prefix ) {
		$like[] = $wpdb->prepare( 'option_name LIKE %s', $wpdb->esc_like( $prefix ) . '%' );
	}
	$snap['options'] = $like ? $wpdb->get_results( "SELECT option_name, option_value, autoload FROM {$p}options WHERE " . implode( ' OR ', $like ) . ' ORDER BY option_name', ARRAY_A ) : array();
	return $snap;
}

if ( '--base' === $arg ) {
	echo json_encode( scf_parity_export_base(), JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE ), "\n";
	exit( 0 );
}

$case = json_decode( file_get_contents( $arg ), true );
if ( ! is_array( $case ) || empty( $case['id'] ) || ! isset( $case['steps'] ) ) {
	fwrite( STDERR, "bad case file $arg\n" );
	exit( 2 );
}

scf_parity_reset_auto_increment();
$base = scf_parity_max_ids();
$wpdb->query( 'START TRANSACTION' );

wp_set_current_user( isset( $case['user'] ) ? (int) $case['user'] : 1 );

$bound   = array();
$results = array();
try {
	foreach ( $case['steps'] as $i => $step ) {
		$args = scf_parity_resolve( $step['args'] ?? array(), $bound );
		ob_start();
		$ret = scf_parity_call( $step['call'], $args );
		$out = ob_get_clean();
		if ( isset( $step['as'] ) ) {
			$bound[ $step['as'] ] = $ret;
		}
		if ( ! array_key_exists( 'record', $step ) || $step['record'] ) {
			$plain     = scf_parity_plain( $ret );
			$results[] = array(
				'step' => $i,
				'call' => $step['call'],
				'ret'  => serialize( $plain ),
				'json' => $plain,
				'out'  => $out,
			);
		}
	}
	$patterns = array_merge( array( 'options_', '_options_' ), $case['snapshot_options'] ?? array() );
	$snapshot = scf_parity_snapshot( $base, $patterns );
} finally {
	$wpdb->query( 'ROLLBACK' );
}

echo json_encode(
	array(
		'id'       => $case['id'],
		'results'  => $results,
		'snapshot' => $snapshot,
	),
	JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_PARTIAL_OUTPUT_ON_ERROR
), "\n";
