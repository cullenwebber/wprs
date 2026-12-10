<?php
// Dumps the e2e rows of the PHP site as JSON with values maybe_unserialize()d.
$_SERVER['HTTP_HOST']='127.0.0.1:8095'; $_SERVER['REQUEST_URI']='/';
require $argv[1].'/wp-load.php'; global $wpdb;
$out=array();
foreach ( $wpdb->get_results("SELECT post_id o, meta_key k, meta_value v FROM {$wpdb->postmeta} WHERE meta_key LIKE '%e2e%' ORDER BY meta_id", ARRAY_A) as $r ) $out[]=array('postmeta',$r['o'],$r['k'],maybe_unserialize($r['v']));
foreach ( $wpdb->get_results("SELECT term_id o, meta_key k, meta_value v FROM {$wpdb->termmeta} WHERE meta_key LIKE '%e2e%' ORDER BY meta_id", ARRAY_A) as $r ) $out[]=array('termmeta',$r['o'],$r['k'],maybe_unserialize($r['v']));
foreach ( $wpdb->get_results("SELECT user_id o, meta_key k, meta_value v FROM {$wpdb->usermeta} WHERE meta_key LIKE '%e2e%' ORDER BY umeta_id", ARRAY_A) as $r ) $out[]=array('usermeta',$r['o'],$r['k'],maybe_unserialize($r['v']));
foreach ( $wpdb->get_results("SELECT 0 o, option_name k, option_value v FROM {$wpdb->options} WHERE option_name LIKE '%options_e2e%' ORDER BY option_name", ARRAY_A) as $r ) $out[]=array('options',$r['o'],$r['k'],maybe_unserialize($r['v']));
foreach ( $wpdb->get_results("SELECT ID o, post_name k, post_content v FROM {$wpdb->posts} WHERE post_type LIKE 'acf-%' ORDER BY ID", ARRAY_A) as $r ) $out[]=array('acfpost',$r['o'],$r['k'],maybe_unserialize($r['v']));
echo json_encode($out, JSON_UNESCAPED_UNICODE|JSON_UNESCAPED_SLASHES);
