<div class="content" data-label="<?php echo esc_attr($args['label'] ?? ''); ?>" data-global="<?php global $post; echo (int)$post->ID; ?>"><?php the_content(); ?></div>
