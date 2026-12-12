<?php get_header(); ?>
<?php while (have_posts()) : the_post(); ?>
<article id="post-<?php the_ID(); ?>">
<?php the_title('<h1>', '</h1>'); ?>
<?php echo hello_classic_meta(); ?>
<?php get_template_part('parts/content', get_post_type(), ['label' => 'via-args']); ?>
</article>
<?php endwhile; ?>
<?php get_footer(); ?>
