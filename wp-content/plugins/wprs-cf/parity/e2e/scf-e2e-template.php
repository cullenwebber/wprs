<?php
/**
 * Plugin Name: SCF e2e template
 * Description: The e2e "theme template": [scf_e2e] prints the SCF template
 * API output (the_field, get_field, get_fields, have_rows) for the current
 * post, term_1, user_1 and the options store. Installed as a mu-plugin on
 * the PHP side only; wprs has no PHP templates (docs/scf-e2e.md).
 */
add_shortcode(
	'scf_e2e',
	function () {
		$types = array( 'text', 'textarea', 'number', 'range', 'email', 'url', 'password', 'select', 'checkbox', 'radio', 'button_group', 'true_false' );
		ob_start();
		foreach ( array( get_the_ID(), 'term_1', 'user_1', 'option' ) as $object ) {
			echo '<section class="scf-e2e" data-object="' . esc_attr( $object ) . '"><dl>';
			foreach ( $types as $t ) {
				echo '<dt>e2e_' . esc_html( $t ) . '</dt><dd class="the-field">';
				the_field( 'e2e_' . $t, $object );
				echo '</dd><dd class="get-field">' . esc_html( wp_json_encode( get_field( 'e2e_' . $t, $object ) ) ) . '</dd>';
			}
			echo '</dl><pre class="get-fields">' . esc_html( wp_json_encode( get_fields( $object ) ) ) . '</pre>';
			echo '<p class="have-rows">' . ( have_rows( 'e2e_text', $object ) ? 'rows' : 'no rows' ) . '</p></section>';
		}
		return ob_get_clean();
	}
);
