<?php
/**
 * Extract the SCF API surface for the parity ledger (docs/scf-parity.md).
 *
 * Reads PHP files with token_get_all() only; never includes or runs them.
 * Usage: php ledger_extract.php <scf-root> > surface.json
 */

$root = rtrim( $argv[1] ?? '', '/' );
if ( '' === $root || ! is_dir( $root ) ) {
	fwrite( STDERR, "usage: php ledger_extract.php <scf-root>\n" );
	exit( 2 );
}

$files = array();
$it    = new RecursiveIteratorIterator( new RecursiveDirectoryIterator( $root, FilesystemIterator::SKIP_DOTS ) );
foreach ( $it as $f ) {
	$rel = substr( $f->getPathname(), strlen( $root ) + 1 );
	if ( substr( $rel, -4 ) !== '.php' ) {
		continue;
	}
	if ( strpos( $rel, 'vendor/' ) === 0 || strpos( $rel, 'lang/' ) === 0 ) {
		continue;
	}
	$files[] = $rel;
}
sort( $files );

$items = array();
function add_item( &$items, $kind, $id, $file, $line, $extra = array() ) {
	$key = $kind . "\0" . $id;
	if ( isset( $items[ $key ] ) ) {
		$items[ $key ]['refs'][] = $file . ':' . $line;
		return;
	}
	$items[ $key ] = array_merge(
		array(
			'kind' => $kind,
			'id'   => $id,
			'file' => $file,
			'line' => $line,
			'refs' => array(),
		),
		$extra
	);
}

/** Source text of a token list slice, whitespace collapsed. */
function arg_text( $tokens, $from, $to ) {
	$s = '';
	for ( $i = $from; $i < $to; $i++ ) {
		$s .= is_array( $tokens[ $i ] ) ? $tokens[ $i ][1] : $tokens[ $i ];
	}
	return trim( preg_replace( '/\s+/', ' ', $s ) );
}

/** Split the call argument list starting at the '(' index into raw texts. */
function call_args( $tokens, $open ) {
	$depth = 0;
	$args  = array();
	$start = $open + 1;
	$n     = count( $tokens );
	for ( $i = $open; $i < $n; $i++ ) {
		$t = $tokens[ $i ];
		$c = is_array( $t ) ? null : $t;
		if ( is_array( $t ) && in_array( $t[0], array( T_CURLY_OPEN, T_DOLLAR_OPEN_CURLY_BRACES ), true ) ) {
			++$depth;
			continue;
		}
		if ( '(' === $c || '[' === $c || '{' === $c ) {
			++$depth;
		} elseif ( ')' === $c || ']' === $c || '}' === $c ) {
			--$depth;
			if ( 0 === $depth ) {
				$args[] = arg_text( $tokens, $start, $i );
				return $args;
			}
		} elseif ( ',' === $c && 1 === $depth ) {
			$args[] = arg_text( $tokens, $start, $i );
			$start  = $i + 1;
		}
	}
	return $args;
}

function unquote( $s ) {
	if ( strlen( $s ) >= 2 && ( "'" === $s[0] || '"' === $s[0] ) && substr( $s, -1 ) === $s[0] ) {
		return substr( $s, 1, -1 );
	}
	return $s;
}

foreach ( $files as $rel ) {
	$src    = file_get_contents( $root . '/' . $rel );
	$tokens = token_get_all( $src );
	$n      = count( $tokens );

	$class_stack = array(); // [name, depth_at_open, extends]
	$depth       = 0;
	$pending     = null;
	$fn_depth    = array(); // closure / function nesting guard

	for ( $i = 0; $i < $n; $i++ ) {
		$t = $tokens[ $i ];
		if ( ! is_array( $t ) ) {
			if ( '{' === $t ) {
				++$depth;
				if ( $pending ) {
					$class_stack[] = array( $pending[0], $depth, $pending[1] );
					$pending       = null;
				}
			} elseif ( '}' === $t ) {
				if ( $class_stack && end( $class_stack )[1] === $depth ) {
					array_pop( $class_stack );
				}
				--$depth;
			}
			continue;
		}
		if ( in_array( $t[0], array( T_CURLY_OPEN, T_DOLLAR_OPEN_CURLY_BRACES ), true ) ) {
			++$depth;
			continue;
		}
		$line = $t[2];

		// class / interface / trait declarations.
		if ( in_array( $t[0], array( T_CLASS, T_INTERFACE, T_TRAIT ), true ) ) {
			// Skip `::class` and anonymous classes.
			$prev = $i - 1;
			while ( $prev >= 0 && is_array( $tokens[ $prev ] ) && T_WHITESPACE === $tokens[ $prev ][0] ) {
				--$prev;
			}
			if ( $prev >= 0 && is_array( $tokens[ $prev ] ) && in_array( $tokens[ $prev ][0], array( T_DOUBLE_COLON, T_NEW ), true ) ) {
				continue;
			}
			$j = $i + 1;
			while ( $j < $n && is_array( $tokens[ $j ] ) && T_WHITESPACE === $tokens[ $j ][0] ) {
				++$j;
			}
			if ( ! is_array( $tokens[ $j ] ) || T_STRING !== $tokens[ $j ][0] ) {
				continue;
			}
			$name    = $tokens[ $j ][1];
			$extends = '';
			for ( $k = $j + 1; $k < $n && '{' !== $tokens[ $k ]; $k++ ) {
				if ( is_array( $tokens[ $k ] ) && T_EXTENDS === $tokens[ $k ][0] ) {
					for ( $m = $k + 1; $m < $n; $m++ ) {
						if ( is_array( $tokens[ $m ] ) && in_array( $tokens[ $m ][0], array( T_STRING, T_NAME_QUALIFIED, T_NAME_FULLY_QUALIFIED ), true ) ) {
							$extends = ltrim( $tokens[ $m ][1], '\\' );
							break;
						}
					}
				}
			}
			$kind = T_CLASS === $t[0] ? 'class' : ( T_INTERFACE === $t[0] ? 'interface' : 'trait' );
			add_item( $items, 'class', $name, $rel, $line, array( 'type' => $kind, 'extends' => $extends ) );
			$pending = array( $name, $extends );
			continue;
		}

		// functions and methods.
		if ( T_FUNCTION === $t[0] ) {
			$j = $i + 1;
			while ( $j < $n && is_array( $tokens[ $j ] ) && T_WHITESPACE === $tokens[ $j ][0] ) {
				++$j;
			}
			if ( '&' === $tokens[ $j ] ) {
				++$j;
				while ( $j < $n && is_array( $tokens[ $j ] ) && T_WHITESPACE === $tokens[ $j ][0] ) {
					++$j;
				}
			}
			if ( ! is_array( $tokens[ $j ] ) || T_STRING !== $tokens[ $j ][0] ) {
				continue; // closure.
			}
			$name = $tokens[ $j ][1];
			if ( $class_stack && end( $class_stack )[1] === $depth ) {
				add_item( $items, 'method', end( $class_stack )[0] . '::' . $name, $rel, $line );
			} elseif ( ! $class_stack ) {
				add_item( $items, 'function', $name, $rel, $line );
			}
			continue;
		}

		// Property assignments that define registrations: $this->name / public $action.
		if ( T_VARIABLE === $t[0] && $class_stack ) {
			$cls     = end( $class_stack );
			$extends = $cls[2];
			$prop    = null;
			if ( '$this' === $t[1] && isset( $tokens[ $i + 1 ] ) && is_array( $tokens[ $i + 1 ] ) && T_OBJECT_OPERATOR === $tokens[ $i + 1 ][0] ) {
				$prop = $tokens[ $i + 2 ][1] ?? null;
				$k    = $i + 3;
			} elseif ( '$action' === $t[1] || '$name' === $t[1] ) {
				$prop = substr( $t[1], 1 );
				$k    = $i + 1;
			}
			if ( $prop ) {
				while ( $k < $n && is_array( $tokens[ $k ] ) && T_WHITESPACE === $tokens[ $k ][0] ) {
					++$k;
				}
				if ( isset( $tokens[ $k ] ) && '=' === $tokens[ $k ] ) {
					++$k;
					while ( $k < $n && is_array( $tokens[ $k ] ) && T_WHITESPACE === $tokens[ $k ][0] ) {
						++$k;
					}
					if ( is_array( $tokens[ $k ] ) && T_CONSTANT_ENCAPSED_STRING === $tokens[ $k ][0] ) {
						$val = unquote( $tokens[ $k ][1] );
						if ( 'name' === $prop && 0 === strpos( strtolower( $extends ), 'acf_field' ) ) {
							add_item( $items, 'field_type', $val, $rel, $line, array( 'class' => $cls[0] ) );
						} elseif ( 'name' === $prop && in_array( $extends, array( 'ACF_Location', 'acf_location', 'ACF_Legacy_Location' ), true ) ) {
							add_item( $items, 'location_rule', $val, $rel, $line, array( 'class' => $cls[0] ) );
						} elseif ( 'action' === $prop && 'ACF_Ajax' === $extends ) {
							add_item( $items, 'ajax', 'wp_ajax_' . $val, $rel, $line, array( 'class' => $cls[0] ) );
						}
					}
				}
			}
			continue;
		}

		// Calls of interest.
		if ( T_STRING === $t[0] ) {
			$fname = strtolower( $t[1] );
			$j     = $i + 1;
			while ( $j < $n && is_array( $tokens[ $j ] ) && T_WHITESPACE === $tokens[ $j ][0] ) {
				++$j;
			}
			if ( ! isset( $tokens[ $j ] ) || '(' !== $tokens[ $j ] ) {
				continue;
			}
			// Skip declarations (handled above).
			$p = $i - 1;
			while ( $p >= 0 && is_array( $tokens[ $p ] ) && T_WHITESPACE === $tokens[ $p ][0] ) {
				--$p;
			}
			if ( $p >= 0 && is_array( $tokens[ $p ] ) && T_FUNCTION === $tokens[ $p ][0] ) {
				continue;
			}
			$hook_fns = array( 'do_action', 'apply_filters', 'do_action_ref_array', 'apply_filters_ref_array', 'acf_do_action', 'acf_apply_filters', 'do_action_deprecated', 'apply_filters_deprecated' );
			if ( in_array( $fname, $hook_fns, true ) ) {
				$args = call_args( $tokens, $j );
				if ( $args ) {
					$kind = strpos( $fname, 'action' ) !== false ? 'action' : 'filter';
					add_item( $items, 'hook', unquote( $args[0] ), $rel, $line, array( 'type' => $kind ) );
				}
			} elseif ( 'add_action' === $fname || 'add_filter' === $fname ) {
				$args = call_args( $tokens, $j );
				$h    = $args ? unquote( $args[0] ) : '';
				if ( strpos( $h, 'wp_ajax_' ) === 0 ) {
					add_item( $items, 'ajax', $h, $rel, $line );
				}
			} elseif ( 'register_rest_route' === $fname || 'register_rest_field' === $fname ) {
				$args = call_args( $tokens, $j );
				add_item( $items, 'rest', $fname . '(' . implode( ', ', array_slice( $args, 0, 2 ) ) . ')', $rel, $line );
			} elseif ( in_array( $fname, array( 'add_menu_page', 'add_submenu_page', 'add_options_page' ), true ) ) {
				$args = call_args( $tokens, $j );
				$slug = 'add_submenu_page' === $fname ? ( $args[4] ?? '' ) : ( 'add_menu_page' === $fname ? ( $args[3] ?? '' ) : ( $args[3] ?? '' ) );
				$parent = 'add_submenu_page' === $fname ? unquote( $args[0] ?? '' ) : '';
				add_item( $items, 'admin_screen', ( $parent ? $parent . ' > ' : '' ) . unquote( $slug ), $rel, $line );
			} elseif ( 'add_command' === $fname ) {
				$args = call_args( $tokens, $j );
				add_item( $items, 'cli', unquote( $args[0] ?? '' ), $rel, $line );
			} elseif ( 'wp_register_ability' === $fname ) {
				$args = call_args( $tokens, $j );
				add_item( $items, 'ability', unquote( $args[0] ?? '' ), $rel, $line );
			} elseif ( 'register_block_type' === $fname ) {
				$args = call_args( $tokens, $j );
				add_item( $items, 'block', $args[0] ?? '', $rel, $line );
			} elseif ( 'acf_register_store' === $fname ) {
				$args = call_args( $tokens, $j );
				add_item( $items, 'store', unquote( $args[0] ?? '' ), $rel, $line );
			}
		}
	}
}

$out = array_values( $items );
usort(
	$out,
	function ( $a, $b ) {
		return array( $a['kind'], $a['file'], $a['line'], $a['id'] ) <=> array( $b['kind'], $b['file'], $b['line'], $b['id'] );
	}
);
echo json_encode( $out, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES ), "\n";
