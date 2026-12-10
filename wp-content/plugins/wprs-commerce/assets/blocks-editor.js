/**
 * WPRS Commerce — Gutenberg Visual Block Inserter Registration.
 *
 * Zero-build vanilla JS registering the 5 dynamic WooCommerce-compatible blocks:
 *   - woocommerce/product-grid
 *   - woocommerce/mini-cart
 *   - woocommerce/cart
 *   - woocommerce/checkout
 *   - woocommerce/featured-product
 */
(function (wp) {
	'use strict';

	if (!wp || !wp.blocks || !wp.element) {
		return;
	}

	var registerBlockType = wp.blocks.registerBlockType;
	var el = wp.element.createElement;
	var Fragment = wp.element.Fragment;
	var blockEditor = wp.blockEditor || wp.editor || {};
	var InspectorControls = blockEditor.InspectorControls;
	var useBlockProps = blockEditor.useBlockProps || function () { return {}; };
	var components = wp.components || {};
	var PanelBody = components.PanelBody;
	var RangeControl = components.RangeControl;
	var TextControl = components.TextControl;
	var ToggleControl = components.ToggleControl;
	var SelectControl = components.SelectControl;
	var Placeholder = components.Placeholder;
	var ServerSideRender = wp.serverSideRender && (wp.serverSideRender.default || wp.serverSideRender);

	function resolveCategory() {
		if (typeof wp.blocks.getCategories === 'function') {
			var cats = wp.blocks.getCategories() || [];
			for (var i = 0; i < cats.length; i++) {
				if (cats[i] && cats[i].slug === 'woocommerce') {
					return 'woocommerce';
				}
			}
		}
		return 'widgets';
	}

	var category = resolveCategory();

	function renderPreview(blockName, attributes, label) {
		if (ServerSideRender) {
			return el(ServerSideRender, {
				block: blockName,
				attributes: attributes
			});
		}
		if (Placeholder) {
			return el(Placeholder, {
				label: label,
				instructions: 'Server-rendered WPRS Commerce block (' + blockName + ').'
			});
		}
		return el('div', { className: 'wpc-editor-placeholder' }, label + ' (' + blockName + ')');
	}

	// 1. woocommerce/product-grid
	registerBlockType('woocommerce/product-grid', {
		apiVersion: 2,
		title: 'Product Grid',
		description: 'Display a customizable grid of products from your store.',
		category: category,
		icon: 'grid-view',
		keywords: ['woocommerce', 'products', 'shop', 'grid', 'catalog'],
		attributes: {
			columns: { type: 'number', default: 3 },
			limit: { type: 'number', default: 6 },
			category: { type: 'string', default: '' },
			featured: { type: 'boolean', default: false },
			onSale: { type: 'boolean', default: false },
			orderby: { type: 'string', default: 'date' },
			showPrice: { type: 'boolean', default: true },
			showAddToCart: { type: 'boolean', default: true }
		},
		edit: function (props) {
			var attrs = props.attributes;
			var setAttributes = props.setAttributes;
			var blockProps = useBlockProps();

			// Only forward featured/onSale to SSR when enabled so false doesn't filter out items.
			var previewAttrs = {
				columns: attrs.columns,
				limit: attrs.limit,
				category: attrs.category,
				orderby: attrs.orderby,
				showPrice: attrs.showPrice,
				showAddToCart: attrs.showAddToCart
			};
			if (attrs.featured) {
				previewAttrs.featured = true;
			}
			if (attrs.onSale) {
				previewAttrs.onSale = true;
			}

			var controls = InspectorControls && PanelBody
				? el(
					InspectorControls,
					null,
					el(
						PanelBody,
						{ title: 'Grid Layout & Query', initialOpen: true },
						RangeControl && el(RangeControl, {
							label: 'Columns',
							value: attrs.columns,
							min: 1,
							max: 6,
							onChange: function (val) { setAttributes({ columns: val || 3 }); }
						}),
						RangeControl && el(RangeControl, {
							label: 'Products Limit',
							value: attrs.limit,
							min: 1,
							max: 48,
							onChange: function (val) { setAttributes({ limit: val || 6 }); }
						}),
						TextControl && el(TextControl, {
							label: 'Category Slug',
							help: 'Leave empty to show products from all categories.',
							value: attrs.category || '',
							onChange: function (val) { setAttributes({ category: val }); }
						}),
						SelectControl && el(SelectControl, {
							label: 'Order By',
							value: attrs.orderby || 'date',
							options: [
								{ label: 'Newest', value: 'date' },
								{ label: 'Price: Low to High', value: 'price' },
								{ label: 'Price: High to Low', value: 'price-desc' },
								{ label: 'Title', value: 'title' },
								{ label: 'Popularity', value: 'popularity' },
								{ label: 'Rating', value: 'rating' },
								{ label: 'Menu Order', value: 'menu_order' }
							],
							onChange: function (val) { setAttributes({ orderby: val }); }
						}),
						ToggleControl && el(ToggleControl, {
							label: 'Featured Products Only',
							checked: !!attrs.featured,
							onChange: function (val) { setAttributes({ featured: !!val }); }
						}),
						ToggleControl && el(ToggleControl, {
							label: 'On-Sale Products Only',
							checked: !!attrs.onSale,
							onChange: function (val) { setAttributes({ onSale: !!val }); }
						})
					),
					el(
						PanelBody,
						{ title: 'Display Options', initialOpen: true },
						ToggleControl && el(ToggleControl, {
							label: 'Show Price',
							checked: !!attrs.showPrice,
							onChange: function (val) { setAttributes({ showPrice: !!val }); }
						}),
						ToggleControl && el(ToggleControl, {
							label: 'Show Add to Cart Button',
							checked: !!attrs.showAddToCart,
							onChange: function (val) { setAttributes({ showAddToCart: !!val }); }
						})
					)
				)
				: null;

			return el(
				Fragment,
				null,
				controls,
				el(
					'div',
					blockProps,
					renderPreview('woocommerce/product-grid', previewAttrs, 'Product Grid')
				)
			);
		},
		save: function () {
			return null;
		}
	});

	// 2. woocommerce/mini-cart
	registerBlockType('woocommerce/mini-cart', {
		apiVersion: 2,
		title: 'Mini-Cart',
		description: 'Display a compact shopping cart button with a slide-down drawer.',
		category: category,
		icon: 'cart',
		keywords: ['woocommerce', 'cart', 'mini-cart', 'basket'],
		attributes: {
			hasHiddenPrice: { type: 'boolean', default: false }
		},
		edit: function (props) {
			var attrs = props.attributes;
			var setAttributes = props.setAttributes;
			var blockProps = useBlockProps();

			var controls = InspectorControls && PanelBody
				? el(
					InspectorControls,
					null,
					el(
						PanelBody,
						{ title: 'Mini-Cart Settings', initialOpen: true },
						ToggleControl && el(ToggleControl, {
							label: 'Hide Price Total',
							checked: !!attrs.hasHiddenPrice,
							onChange: function (val) { setAttributes({ hasHiddenPrice: !!val }); }
						})
					)
				)
				: null;

			return el(
				Fragment,
				null,
				controls,
				el(
					'div',
					blockProps,
					renderPreview('woocommerce/mini-cart', attrs, 'Mini-Cart')
				)
			);
		},
		save: function () {
			return null;
		}
	});

	// 3. woocommerce/cart
	registerBlockType('woocommerce/cart', {
		apiVersion: 2,
		title: 'Cart',
		description: 'Display the full interactive shopping cart and coupon form.',
		category: category,
		icon: 'cart',
		keywords: ['woocommerce', 'cart', 'shopping', 'basket'],
		attributes: {},
		edit: function (props) {
			var blockProps = useBlockProps();
			return el(
				'div',
				blockProps,
				renderPreview('woocommerce/cart', props.attributes || {}, 'Cart')
			);
		},
		save: function () {
			return null;
		}
	});

	// 4. woocommerce/checkout
	registerBlockType('woocommerce/checkout', {
		apiVersion: 2,
		title: 'Checkout',
		description: 'Display the checkout form with billing, shipping, and payment methods.',
		category: category,
		icon: 'money-alt',
		keywords: ['woocommerce', 'checkout', 'payment', 'order'],
		attributes: {},
		edit: function (props) {
			var blockProps = useBlockProps();
			return el(
				'div',
				blockProps,
				renderPreview('woocommerce/checkout', props.attributes || {}, 'Checkout')
			);
		},
		save: function () {
			return null;
		}
	});

	// 5. woocommerce/featured-product
	registerBlockType('woocommerce/featured-product', {
		apiVersion: 2,
		title: 'Featured Product',
		description: 'Highlight a single product with a call-to-action banner.',
		category: category,
		icon: 'star-filled',
		keywords: ['woocommerce', 'featured', 'product', 'hero', 'spotlight'],
		attributes: {
			productId: { type: 'number', default: 0 },
			slug: { type: 'string', default: '' },
			ctaText: { type: 'string', default: 'Shop Now' }
		},
		edit: function (props) {
			var attrs = props.attributes;
			var setAttributes = props.setAttributes;
			var blockProps = useBlockProps();

			var controls = InspectorControls && PanelBody
				? el(
					InspectorControls,
					null,
					el(
						PanelBody,
						{ title: 'Featured Product Settings', initialOpen: true },
						TextControl && el(TextControl, {
							label: 'Product ID',
							type: 'number',
							help: 'Numeric product ID (leave 0 to match by slug or first featured product).',
							value: attrs.productId ? String(attrs.productId) : '',
							onChange: function (val) {
								var parsed = parseInt(val, 10);
								setAttributes({ productId: isNaN(parsed) || parsed < 0 ? 0 : parsed });
							}
						}),
						TextControl && el(TextControl, {
							label: 'Product Slug',
							help: 'Optional product slug fallback when Product ID is 0.',
							value: attrs.slug || '',
							onChange: function (val) { setAttributes({ slug: val }); }
						}),
						TextControl && el(TextControl, {
							label: 'Button Text',
							value: attrs.ctaText || '',
							onChange: function (val) { setAttributes({ ctaText: val }); }
						})
					)
				)
				: null;

			return el(
				Fragment,
				null,
				controls,
				el(
					'div',
					blockProps,
					renderPreview('woocommerce/featured-product', attrs, 'Featured Product')
				)
			);
		},
		save: function () {
			return null;
		}
	});
})(window.wp);
