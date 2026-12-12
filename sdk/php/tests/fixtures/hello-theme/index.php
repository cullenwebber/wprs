<?php get_header(); ?>
<main class="index">
<?php while (have_posts()) : the_post(); ?>
<h2><a href="<?php the_permalink(); ?>"><?php the_title(); ?></a></h2>
<?php endwhile; ?>
<?php if (is_404()) : ?><p>Not found</p><?php endif; ?>
</main>
<?php get_footer(); ?>
