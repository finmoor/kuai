//! 一行里放得下几个放几个，靠右排；放不下的交给末尾的一个（「+3 ⌄」）。放哪几个照 [`fr_core::repo_tabs::fit_tabs`]。

use gpui_kit::*;

type More = Box<dyn FnOnce(Vec<usize>, &mut Window, &mut App) -> AnyElement>;

pub struct FitRow {
    items: Vec<AnyElement>,
    /// 一定要露着的
    on: Option<usize>,
    height: f32,
    gap: f32,
    /// 末尾那个占多宽
    room: f32,
    more: Option<More>,
}

/// `more` 照收起来的那几个（第几个）画末尾的那个，最宽 `room`。
pub fn fit_row(
    items: Vec<AnyElement>,
    on: Option<usize>,
    (height, gap, room): (f32, f32, f32),
    more: impl FnOnce(Vec<usize>, &mut Window, &mut App) -> AnyElement + 'static,
) -> FitRow {
    FitRow {
        items,
        on,
        height,
        gap,
        room,
        more: Some(Box::new(more)),
    }
}

impl IntoElement for FitRow {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for FitRow {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(self.height).into();
        style.min_size.width = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let free = size(AvailableSpace::MaxContent, AvailableSpace::MinContent);
        let measure = |item: &mut AnyElement, window: &mut Window, cx: &mut App| {
            f32::from(item.layout_as_root(free, window, cx).width)
        };
        let widths: Vec<f32> = (self.items.iter_mut())
            .map(|item| measure(item, window, cx))
            .collect();
        let wide = f32::from(bounds.size.width);
        let shown = fr_core::repo_tabs::fit_tabs(&widths, self.on, wide, self.room, self.gap);
        let hidden: Vec<usize> = (0..widths.len()).filter(|at| !shown.contains(at)).collect();
        let mut row: Vec<(AnyElement, f32)> = (self.items.drain(..).enumerate())
            .filter(|(at, _)| shown.contains(at))
            .map(|(at, item)| (item, widths[at]))
            .collect();
        if !hidden.is_empty()
            && let Some(more) = self.more.take()
        {
            let mut more = more(hidden, window, cx);
            let width = measure(&mut more, window, cx);
            row.push((more, width));
        }
        let gaps = row.len().saturating_sub(1) as f32 * self.gap;
        let total = row.iter().map(|(_, width)| width).sum::<f32>() + gaps;
        let mut left = bounds.left() + px((wide - total).max(0.));
        (row.into_iter())
            .map(|(mut item, width)| {
                item.prepaint_at(point(left, bounds.top()), window, cx);
                left += px(width + self.gap);
                item
            })
            .collect()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        row: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for item in row {
            item.paint(window, cx);
        }
    }
}
