use crate::{
    AnyElement, App, Bounds, Element, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, Window,
};

/// Builds a `Deferred` element, which delays the layout and paint of its child.
pub fn deferred(child: impl IntoElement) -> Deferred {
    Deferred {
        child: Some(child.into_any_element()),
        priority: 0,
    }
}

/// An element which delays the painting of its child until after all of
/// its ancestors, while keeping its layout as part of the current element tree.
pub struct Deferred {
    child: Option<AnyElement>,
    priority: usize,
}

impl Deferred {
    /// Sets the `priority` value of the `deferred` element, which
    /// determines the drawing order relative to other deferred elements,
    /// with higher values being drawn on top.
    pub fn with_priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }
}

impl Element for Deferred {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<crate::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout_id = self.child.as_mut().unwrap().request_layout(window, cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let child = self.child.take().unwrap();
        let element_offset = window.element_offset();
        window.defer_draw(child, element_offset, self.priority, None)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

impl Deferred {
    /// Sets a priority for the element. A higher priority conceptually means painting the element
    /// on top of deferred draws with a lower priority (i.e. closer to the viewer).
    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use crate::{
        AnyView, App, AvailableSpace, Bounds, ContentMask, Context, Entity, HitboxBehavior, Hsla,
        Modifiers, MouseButton, Pixels, Point, SharedString, StyleRefinement, TestAppContext,
        VisualTestContext, Window, anchored, blue, canvas, deferred, div, fill, green, point,
        prelude::*, px, red, size,
    };

    struct SubscriptionLeaf {
        value: usize,
        output: Rc<Cell<usize>>,
    }

    struct SubscriptionPanel {
        leaf: Entity<SubscriptionLeaf>,
        deferred_child: bool,
        renders: Rc<Cell<usize>>,
    }

    impl Render for SubscriptionPanel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let leaf = self.leaf.clone();
            let child = crate::canvas(
                |_, _, _| {},
                move |_, _, _, cx| {
                    let leaf = leaf.read(cx);
                    leaf.output.set(leaf.value);
                },
            )
            .size(px(50.));
            if self.deferred_child {
                deferred(child).into_any_element()
            } else {
                child.into_any_element()
            }
        }
    }

    struct SubscriptionRoot {
        panel: Entity<SubscriptionPanel>,
        deferred_panel: bool,
        renders: Rc<Cell<usize>>,
    }

    impl Render for SubscriptionRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let panel = self
                .panel
                .clone()
                .cached(StyleRefinement::default().size(px(100.)));
            if self.deferred_panel {
                deferred(panel).into_any_element()
            } else {
                panel.into_any_element()
            }
        }
    }

    #[gpui::test]
    fn test_cached_reuse_keeps_entity_subscriptions(cx: &mut TestAppContext) {
        for deferred_child in [true, false] {
            for deferred_panel in [false, true] {
                let output = Rc::new(Cell::new(0));
                let renders = Rc::new(Cell::new(0));
                let root_renders = Rc::new(Cell::new(0));
                let leaf = cx.new(|_| SubscriptionLeaf {
                    value: 1,
                    output: output.clone(),
                });
                let panel = cx.new(|_| SubscriptionPanel {
                    leaf: leaf.clone(),
                    deferred_child,
                    renders: renders.clone(),
                });
                let window = cx.open_window(size(px(800.), px(600.)), |_, _| SubscriptionRoot {
                    panel,
                    deferred_panel,
                    renders: root_renders.clone(),
                });
                cx.run_until_parked();
                assert_eq!(output.get(), 1);
                let initial_renders = renders.get();
                for _ in 0..2 {
                    window
                        .update(cx, |_, _, cx| cx.notify())
                        .expect("notify root");
                    cx.run_until_parked();
                    assert_eq!(
                        renders.get(),
                        initial_renders,
                        "panel should reuse its cache"
                    );
                }

                let renders_before_notify = root_renders.get();
                leaf.update(cx, |leaf, cx| {
                    leaf.value = 2;
                    cx.notify();
                });
                cx.run_until_parked();
                let context =
                    format!("deferred child {deferred_child}, deferred panel {deferred_panel}");
                assert!(
                    root_renders.get() > renders_before_notify,
                    "leaf notification should redraw: {context}"
                );
                // A plain entity read has no dispatch-tree path to invalidate the
                // cached panel, so refresh to run the paint callback again.
                window
                    .update(cx, |_, window, _| window.refresh())
                    .expect("refresh canvas");
                cx.run_until_parked();
                assert_eq!(output.get(), 2, "{context}");
            }
        }
    }

    /// A stand-in for a dock panel hosting a popover (deferred draw) whose
    /// content opens another popover (a deferred draw created while
    /// prepainting the first one's content).
    struct PanelView;

    impl Render for PanelView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().key_context("Panel").size_full().child(
                deferred(
                    anchored().position(point(px(10.), px(10.))).child(
                        div().key_context("Popover").w(px(200.)).h(px(200.)).child(
                            deferred(
                                anchored().position(point(px(30.), px(30.))).child(
                                    div()
                                        .key_context("NestedMenu")
                                        .debug_selector(|| "NESTED_MENU".into())
                                        .w(px(50.))
                                        .h(px(50.)),
                                ),
                            )
                            .with_priority(2),
                        ),
                    ),
                )
                .with_priority(1),
            )
        }
    }

    struct RootView {
        panel: Entity<PanelView>,
    }

    impl Render for RootView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().key_context("Root").size_full().child(
                self.panel
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
        }
    }

    /// Regression test for a crash with nested deferred draws (e.g. a popover
    /// menu inside a popover hosted by a cached dock panel). Prepaint indices
    /// recorded during the deferred draw rounds must index the same
    /// `deferred_draws` vector that `reuse_prepaint` slices on the next frame;
    /// previously they were measured against a transient per-round vector, so
    /// reusing the panel's subtree grafted the wrong deferred draws and
    /// panicked in the dispatch tree.
    #[gpui::test]
    fn test_nested_deferred_draws_with_reused_views(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(800.), px(600.)), |_, cx| {
            let panel = cx.new(|_| PanelView);
            RootView { panel }
        });
        cx.run_until_parked();

        let menu_bounds = window
            .update(cx, |_, window, _| {
                window
                    .rendered_frame
                    .debug_bounds
                    .get("NESTED_MENU")
                    .copied()
            })
            .unwrap()
            .expect("NESTED_MENU debug bounds not found");
        assert_eq!(menu_bounds.size, size(px(50.), px(50.)));

        // Re-render only the root view; the panel is cached, so its subtree -
        // including both deferred draw records - is reused from the previous
        // frame.
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.run_until_parked();

        // Reuse the subtree a second time, exercising ranges that were
        // themselves recorded during a reused frame.
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.run_until_parked();

        // Re-render the panel itself again to prove the popovers still draw.
        window
            .update(cx, |root, _, cx| {
                root.panel.update(cx, |_, cx| cx.notify());
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |_, window, _| {
                assert_eq!(window.rendered_frame.deferred_draws.len(), 2);
                assert!(
                    window
                        .rendered_frame
                        .debug_bounds
                        .contains_key("NESTED_MENU")
                );
            })
            .unwrap();
    }

    const LEAF_SIZE: Pixels = px(50.);
    const LEAF_COLOR: Hsla = red();
    const LAYER_COLOR: Hsla = green();
    const ROW_COLOR: Hsla = blue();

    /// A view that counts its renders and the clicks on it. It paints a quad,
    /// text, and a quad in a layer of its own.
    struct PopoverLeaf {
        renders: usize,
        clicks: usize,
    }

    impl Render for PopoverLeaf {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.renders += 1;
            div()
                .debug_selector(|| "LEAF".into())
                .size_full()
                .bg(LEAF_COLOR)
                .child("leaf")
                .child(
                    canvas(
                        |_, _, _| {},
                        |bounds, _, window, _| {
                            window
                                .paint_layer(|window| window.paint_quad(fill(bounds, LAYER_COLOR)))
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|leaf, _, _, _| leaf.clicks += 1),
                )
        }
    }

    /// A view that draws `child`, cached, in a popover at `position`.
    struct PopoverHost {
        child: AnyView,
        position: Point<Pixels>,
        hidden: bool,
        /// Whether to change fonts once, while prepainting the popover, before
        /// the child.
        change_fonts: Rc<Cell<bool>>,
        renders: usize,
    }

    impl Render for PopoverHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders += 1;
            let change_fonts = self.change_fonts.clone();
            let change_fonts = move |_: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                if change_fonts.take() {
                    window.text_system().add_fonts(Vec::new()).unwrap();
                }
            };
            div().size_full().child(deferred(
                anchored().position(self.position).child(
                    div()
                        .size(LEAF_SIZE)
                        .when(self.hidden, |this| this.invisible())
                        .child(canvas(change_fonts, |_, _, _, _| {}).absolute())
                        .child(
                            self.child
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        ),
                ),
            ))
        }
    }

    struct PopoverRoot {
        host: Entity<PopoverHost>,
        rows: usize,
        /// How many lines of text to shape before the popovers are
        /// prepainted, and before they're painted.
        texts: (usize, usize),
        renders: usize,
    }

    /// Shapes `count` distinct lines, like a tooltip measuring its text.
    fn shape_texts(count: usize, window: &mut Window) {
        for index in 0..count {
            let text = SharedString::from(format!("text {index}"));
            let run = window.text_style().to_run(text.len());
            window.text_system().shape_line(text, px(16.), &[run], None);
        }
    }

    impl Render for PopoverRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders += 1;
            let (prepaint_texts, paint_texts) = self.texts;
            div()
                .size_full()
                .child(
                    self.host
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
                .child(canvas(
                    move |_, window, _| shape_texts(prepaint_texts, window),
                    move |_, _, window, _| shape_texts(paint_texts, window),
                ))
                .child(div().absolute().children((0..self.rows).map(|_| {
                    div()
                        .size(px(10.))
                        .bg(ROW_COLOR)
                        .on_mouse_down(MouseButton::Left, |_, _, _| {})
                })))
        }
    }

    /// A root that draws `rows` clickable rows after a cached host, which
    /// draws a cached leaf in a popover, possibly through more such hosts.
    struct PopoverTest<'a> {
        cx: &'a mut VisualTestContext,
        root: Entity<PopoverRoot>,
        hosts: Vec<Entity<PopoverHost>>,
        leaf: Entity<PopoverLeaf>,
        leaf_origin: Point<Pixels>,
    }

    impl<'a> PopoverTest<'a> {
        fn new(cx: &'a mut TestAppContext, rows: usize, depth: usize) -> Self {
            let leaf = cx.new(|_| PopoverLeaf {
                renders: 0,
                clicks: 0,
            });
            let mut hosts = Vec::new();
            let mut child = AnyView::from(leaf.clone());
            let origin = |level: usize| point(px(100. + 200. * level as f32), px(100.));
            for level in (0..depth).rev() {
                let host = cx.new(|_| PopoverHost {
                    child,
                    position: origin(level),
                    hidden: false,
                    change_fonts: Rc::default(),
                    renders: 0,
                });
                child = host.clone().into();
                hosts.insert(0, host);
            }
            let host = hosts[0].clone();
            let (root, cx) = cx.add_window_view(|_, _| PopoverRoot {
                host,
                rows,
                texts: (0, 0),
                renders: 0,
            });
            cx.run_until_parked();
            let test = Self {
                cx,
                root,
                hosts,
                leaf,
                leaf_origin: origin(depth - 1),
            };
            assert_eq!(test.renders(), vec![1; depth + 2]);
            check_leaf(test.cx, &test.leaf, test.leaf_origin, "first frame");
            test
        }

        /// How many times each view rendered: the root, then the hosts from
        /// the outermost, then the leaf.
        fn renders(&self) -> Vec<usize> {
            let cx = &*self.cx;
            let mut renders = vec![self.root.read_with(cx, |root, _| root.renders)];
            renders.extend(
                self.hosts
                    .iter()
                    .map(|host| host.read_with(cx, |host, _| host.renders)),
            );
            renders.push(self.leaf.read_with(cx, |leaf, _| leaf.renders));
            renders
        }

        /// Draws a frame after `update`. Checks that the views down to
        /// `rendered`, in the order of [`Self::renders`], rendered, and that
        /// the views below them reused their caches.
        fn draw(&mut self, context: &str, rendered: usize, update: impl FnOnce(&mut App)) {
            let mut expected = self.renders();
            for renders in &mut expected[..=rendered] {
                *renders += 1;
            }
            self.cx.update(|_, cx| update(cx));
            self.cx.run_until_parked();
            assert_eq!(self.renders(), expected, "{context}: renders");
            if self.hosts[0].read_with(&*self.cx, |host, _| host.hidden) {
                assert_eq!(self.cx.debug_bounds("LEAF"), None, "{context}");
            } else {
                check_leaf(self.cx, &self.leaf, self.leaf_origin, context);
                // A frame drawn for the click would render everything again.
                assert_eq!(self.renders(), expected, "{context}: click draws");
            }
        }

        /// Draws a frame in which only the root renders, with `rows` rows, so
        /// the hosts and their popovers are reused at another offset.
        fn set_rows(&mut self, rows: usize) {
            let root = self.root.clone();
            self.draw(&format!("{rows} rows"), 0, |cx| {
                root.update(cx, |root, cx| {
                    root.rows = rows;
                    cx.notify();
                })
            });
        }

        /// Draws a frame in which only the root renders, shaping `texts` lines
        /// before the popovers' prepaint and paint, so the popovers are reused
        /// at another offset in the frame's text layouts.
        fn set_texts(&mut self, texts: (usize, usize)) {
            let root = self.root.clone();
            self.draw(&format!("{texts:?} texts"), 0, |cx| {
                root.update(cx, |root, cx| {
                    root.texts = texts;
                    cx.notify();
                })
            });
        }

        /// Draws a frame after notifying the view at `depth`, in the order of
        /// [`Self::renders`], so it renders along with its ancestors.
        fn notify(&mut self, depth: usize) {
            let mut views = vec![self.root.entity_id()];
            views.extend(self.hosts.iter().map(|host| host.entity_id()));
            views.push(self.leaf.entity_id());
            let view = views[depth];
            self.draw(&format!("notify view {depth}"), depth, |cx| cx.notify(view));
        }
    }

    /// Checks that `leaf` is drawn at `origin`, with its quads, and that it
    /// gets clicks on it.
    fn check_leaf(
        cx: &mut VisualTestContext,
        leaf: &Entity<PopoverLeaf>,
        origin: Point<Pixels>,
        context: &str,
    ) {
        let bounds = Bounds::new(origin, size(LEAF_SIZE, LEAF_SIZE));
        assert_eq!(cx.debug_bounds("LEAF"), Some(bounds), "{context}");

        let clicks = leaf.read_with(&*cx, |leaf, _| leaf.clicks);
        cx.simulate_click(bounds.center(), Modifiers::none());
        assert_eq!(
            leaf.read_with(&*cx, |leaf, _| leaf.clicks),
            clicks + 1,
            "{context}: click the leaf"
        );

        let (quads, scale_factor) = cx.update(|window, _| {
            let quads = window
                .rendered_frame
                .scene
                .quads
                .iter()
                .filter(|quad| quad.background != ROW_COLOR.into())
                .map(|quad| (quad.background, quad.bounds))
                .collect::<Vec<_>>();
            (quads, window.scale_factor())
        });
        let bounds = bounds.scale(scale_factor);
        assert_eq!(
            quads,
            [(LEAF_COLOR.into(), bounds), (LAYER_COLOR.into(), bounds)],
            "{context}: the leaf's quads"
        );
    }

    /// A cached view in a popover (a deferred draw) of a cached host keeps its
    /// own cache when the host is reused at a lower offset, and then renders
    /// again. Its recorded ranges used to stay where they were recorded, so its
    /// next reuse indexed past the end of the frame and panicked.
    #[gpui::test]
    fn test_cached_view_in_deferred_draw_follows_shrinking_frame(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 20, 1);
        test.set_rows(0);
        test.notify(1);
        test.notify(2);
    }

    /// As above, at a higher offset. The leaf's recorded ranges used to index
    /// the rows' output instead, so its clicks went missing.
    #[gpui::test]
    fn test_cached_view_in_deferred_draw_follows_growing_frame(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 0, 1);
        test.set_rows(20);
        test.notify(1);
        test.notify(2);
    }

    /// As above, through a popover in a popover, each cached.
    #[gpui::test]
    fn test_cached_views_in_nested_deferred_draws_follow_their_parents(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 20, 2);
        test.set_rows(0);
        test.notify(1);
        test.set_rows(30);
        test.notify(2);
        test.notify(3);
    }

    /// Text shaped before a popover is painted, like a tooltip measuring its
    /// text in its first frame, moves the popover's text layouts. The leaf's
    /// recorded paint range used to stay where it was recorded while its host
    /// was reused, so its next reuse indexed past the end of the layouts and
    /// panicked.
    #[gpui::test]
    fn test_cached_view_in_deferred_draw_follows_text_painted_before_it(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 0, 1);
        for texts in [5, 4] {
            test.set_texts((0, texts));
            test.notify(1);
        }
        test.notify(2);
    }

    /// As above, with text shaped before the popover is prepainted.
    #[gpui::test]
    fn test_cached_view_in_deferred_draw_follows_text_prepainted_before_it(
        cx: &mut TestAppContext,
    ) {
        let mut test = PopoverTest::new(cx, 0, 1);
        for texts in [5, 4] {
            test.set_texts((texts, 0));
            test.notify(1);
        }
        test.notify(2);
    }

    /// A popover that changes fonts before its leaf lays its text out records
    /// text layouts from two font generations, so none are reused with it.
    /// The leaf's record must move to the layouts that were reused: none.
    #[gpui::test]
    fn test_cached_view_in_deferred_draw_after_fonts_change_within_it(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 0, 1);
        let (host, leaf) = (test.hosts[0].clone(), test.leaf.clone());
        test.draw("change fonts in the popover", 2, |cx| {
            host.update(cx, |host, cx| {
                host.change_fonts.set(true);
                cx.notify();
            });
            leaf.update(cx, |_, cx| cx.notify());
        });
        test.set_rows(0);
        test.notify(1);
        test.notify(2);
    }

    #[gpui::test]
    fn test_cached_view_in_deferred_draw_after_fonts_change_between_frames(
        cx: &mut TestAppContext,
    ) {
        let mut test = PopoverTest::new(cx, 20, 1);
        test.cx
            .update(|window, _| window.text_system().add_fonts(Vec::new()))
            .unwrap();
        test.set_rows(0);
        test.notify(1);
        test.notify(2);
    }

    /// A cached view prepainted under a hidden parent isn't painted, so it
    /// has nothing to reuse when it's shown again, and renders.
    #[gpui::test]
    fn test_cached_view_renders_when_its_hidden_parent_shows_it(cx: &mut TestAppContext) {
        let mut test = PopoverTest::new(cx, 0, 1);
        for (hidden, rendered) in [(true, 1), (false, 2)] {
            let host = test.hosts[0].clone();
            test.draw(&format!("hidden: {hidden}"), rendered, |cx| {
                host.update(cx, |host, cx| {
                    host.hidden = hidden;
                    cx.notify();
                })
            });
        }
        test.notify(1);
    }

    /// Prepaints a cached leaf like a list that autoscrolls: when `retry` is
    /// set, it prepaints the leaf, then rolls that back to prepaint it again
    /// after another hitbox.
    struct RetryRoot {
        leaf: Entity<PopoverLeaf>,
        retry: bool,
    }

    impl Render for RetryRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (leaf, retry) = (self.leaf.clone(), self.retry);
            let prepaint = move |_: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                let prepaint_leaf = |window: &mut Window, cx: &mut App| {
                    let mut leaf = leaf
                        .clone()
                        .cached(StyleRefinement::default().size_full())
                        .into_any_element();
                    let available_space = size(LEAF_SIZE, LEAF_SIZE).into();
                    leaf.prepaint_as_root(point(px(100.), px(100.)), available_space, window, cx);
                    leaf
                };
                if retry {
                    window
                        .transact(|window| -> Result<(), ()> {
                            prepaint_leaf(window, cx);
                            Err(())
                        })
                        .unwrap_err();
                }
                let bounds = Bounds::new(point(px(0.), px(0.)), size(px(10.), px(10.)));
                window.insert_hitbox(bounds, HitboxBehavior::Normal);
                prepaint_leaf(window, cx)
            };
            canvas(prepaint, |_, mut leaf, window, cx| leaf.paint(window, cx)).size_full()
        }
    }

    /// A cached view prepainted again in a frame, after its first prepaint
    /// was rolled back, renders: what it recorded the first time indexes the
    /// frame being drawn, not the one before.
    #[gpui::test]
    fn test_cached_view_renders_when_prepainted_again_after_rollback(cx: &mut TestAppContext) {
        let leaf = cx.new(|_| PopoverLeaf {
            renders: 0,
            clicks: 0,
        });
        let (root, cx) = cx.add_window_view(|_, _| RetryRoot {
            leaf: leaf.clone(),
            retry: false,
        });
        cx.run_until_parked();
        for (retry, renders) in [(true, 2), (false, 2)] {
            root.update(cx, |root, cx| {
                root.retry = retry;
                cx.notify();
            });
            cx.run_until_parked();
            let context = format!("retry: {retry}");
            check_leaf(cx, &leaf, point(px(100.), px(100.)), &context);
            assert_eq!(
                leaf.read_with(&*cx, |leaf, _| leaf.renders),
                renders,
                "{context}"
            );
        }
    }

    struct MaskedOverlayView(Rc<Cell<usize>>);

    impl Render for MaskedOverlayView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.0.clone();
            let on_click = move |_: &_, _: &mut _, _: &mut _| clicks.set(clicks.get() + 1);
            let overlay = |bounds: Bounds<_>, window: &mut Window, cx: &mut _| {
                let mut overlay = div().size(px(200.)).occlude().into_any_element();
                overlay.layout_as_root(AvailableSpace::min_size(), window, cx);
                let mask = ContentMask {
                    bounds: Bounds::new(bounds.origin, size(px(100.), px(200.))),
                };
                window.defer_draw(overlay, bounds.origin, 1, Some(mask));
            };
            div()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .size(px(200.))
                        .on_mouse_down(MouseButton::Left, on_click),
                )
                .child(canvas(overlay, |_, _, _, _| {}).size_full())
        }
    }

    #[gpui::test]
    fn test_deferred_content_mask_clips_hitboxes(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let clicks = clicks.clone();
            |_, _| MaskedOverlayView(clicks)
        });
        cx.run_until_parked();

        cx.simulate_click(point(px(50.), px(50.)), Modifiers::none());
        assert_eq!(clicks.get(), 0, "the visible overlay should block clicks");

        cx.simulate_click(point(px(150.), px(50.)), Modifiers::none());
        assert_eq!(clicks.get(), 1, "the clipped area should not block clicks");
    }
}
