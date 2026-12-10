<?php
/**
 * Runs an e2e seed spec (parity case format) against a PHP site and keeps
 * the writes: php run-seed.php <site dir> <seed.json>
 */
$_SERVER['HTTP_HOST']   = parse_url( getenv( 'SCF_E2E_HOME' ) ?: 'http://127.0.0.1:8095', PHP_URL_HOST ) . ':' . parse_url( getenv( 'SCF_E2E_HOME' ) ?: 'http://127.0.0.1:8095', PHP_URL_PORT );
$_SERVER['REQUEST_URI'] = '/';
require $argv[1] . '/wp-load.php';
wp_set_current_user( 1 );
$seed  = json_decode( file_get_contents( $argv[2] ), true );
$bound = array();
function scf_e2e_resolve( $value, $bound ) {
	if ( is_string( $value ) && strlen( $value ) > 1 && '@' === $value[0] && '@' !== $value[1] ) {
		$parts = explode( '.', substr( $value, 1 ) );
		$cur   = $bound[ array_shift( $parts ) ];
		foreach ( $parts as $p ) {
			$cur = $cur[ $p ];
		}
		return $cur;
	}
	if ( is_array( $value ) ) {
		foreach ( $value as $k => $v ) {
			$value[ $k ] = scf_e2e_resolve( $v, $bound );
		}
	}
	return $value;
}
foreach ( $seed['steps'] as $i => $step ) {
	$args = scf_e2e_resolve( $step['args'], $bound );
	$ret  = call_user_func_array( $step['call'], $args );
	if ( isset( $step['as'] ) ) {
		$bound[ $step['as'] ] = $ret;
	}
	echo $i, ' ', $step['call'], ' => ', is_scalar( $ret ) ? var_export( $ret, true ) : gettype( $ret ), "\n";
}
