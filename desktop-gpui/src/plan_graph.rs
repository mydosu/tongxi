//! 计划流程图：照 src/plan_layout.ts + src/project_brain_jobs.ts (planFlow / stepDetail / bindPlanFlow) 实现。
//! 包含纯 Rust 分层拓扑布局 + 正交总线/轨道走线算法、可拖拽缩放画布、状态筛选、链路高亮与步骤详情卡。

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{Anchor, DispatchPhase, linear_color_stop, linear_gradient};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    motion::{FLOW_CYCLE_PX, FLOW_SPEED_PX_S, PULSE_CALL_MS},
    types::{BrainJob, BrainOverview, PlanStep},
    ui::{self, text_button, ACCENT2, INK},
    Hub,
};

pub const NODE_W: f32 = 170.0;
pub const NODE_H: f32 = 84.0;
pub const GAP_X: f32 = 40.0;
pub const GAP_Y: f32 = 14.0;

const TRACK: f32 = 10.0;
const PAD: f32 = 18.0;
const RADIUS: f32 = 6.0;
const PORT_GAP: f32 = 12.0;
const PORT_EDGE: f32 = 14.0;
const SEP: f32 = 8.0;
const EPS: f32 = 0.5;
const CORRIDOR_H: f32 = 18.0;

pub const ZOOM_STEPS: [f32; 9] = [0.4, 0.5, 0.6, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0];
pub const ZOOM_MIN: f32 = ZOOM_STEPS[0];
pub const ZOOM_MAX: f32 = ZOOM_STEPS[ZOOM_STEPS.len() - 1];

#[derive(Clone, Debug)]
pub struct LayoutNode {
    pub id: String,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pos {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSeg {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    /// (ctrl_x, ctrl_y, to_x, to_y)
    QuadTo(f32, f32, f32, f32),
}

#[derive(Clone, Debug)]
pub struct RoutedEdge {
    pub from: String,
    pub to: String,
    pub segments: Vec<PathSeg>,
    pub end_x: f32,
    pub end_y: f32,
}

#[derive(Clone, Debug, Default)]
pub struct PlanLayout {
    pub width: f32,
    pub height: f32,
    pub at: HashMap<String, Pos>,
    pub edges: Vec<RoutedEdge>,
}

#[derive(Clone, Debug)]
struct Net {
    lefts: Vec<f32>,
    rights: Vec<f32>,
    lo: f32,
    hi: f32,
    track: isize,
}

impl Net {
    fn vertical(&self) -> bool {
        self.hi - self.lo > EPS
    }
}

fn crossings(a: &Net, b: &Net) -> usize {
    let inside = |y: f32, net: &Net| net.vertical() && y >= net.lo - EPS && y <= net.hi + EPS;
    let bl = b.lefts.iter().filter(|&&y| inside(y, a)).count();
    let ar = a.rights.iter().filter(|&&y| inside(y, b)).count();
    bl + ar
}

fn arrange(nets: &mut [Net]) -> usize {
    let n = nets.len();
    if n == 0 {
        return 0;
    }
    let cost: Vec<Vec<usize>> = (0..n)
        .map(|a| (0..n).map(|b| if a == b { 0 } else { crossings(&nets[a], &nets[b]) }).collect())
        .collect();
    let placed = |seq: &[usize], item: usize| -> (usize, usize) {
        let mut best = 0;
        let mut least = usize::MAX;
        for at in 0..=seq.len() {
            let mut sum = 0;
            for (k, &other) in seq.iter().enumerate() {
                sum += if k < at { cost[other][item] } else { cost[item][other] };
            }
            if sum < least {
                least = sum;
                best = at;
            }
        }
        (best, least)
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        (nets[b].hi - nets[b].lo)
            .partial_cmp(&(nets[a].hi - nets[a].lo))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seq = Vec::with_capacity(n);
    for item in order {
        let (at, _) = placed(&seq, item);
        seq.insert(at, item);
    }
    for _pass in 0..8 {
        let mut moved = false;
        for k in 0..n {
            let item = seq[k];
            let mut rest: Vec<usize> = seq.iter().copied().filter(|&o| o != item).collect();
            let mut now = 0;
            for (m, &other) in seq.iter().enumerate() {
                if m != k {
                    now += if m < k { cost[other][item] } else { cost[item][other] };
                }
            }
            let (at, least) = placed(&rest, item);
            if least < now {
                rest.insert(at, item);
                seq = rest;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    for k in 0..n {
        let idx = seq[k];
        if !nets[idx].vertical() {
            continue;
        }
        let mut track = 0isize;
        for m in 0..k {
            let other_idx = seq[m];
            if nets[other_idx].vertical()
                && nets[idx].lo - SEP <= nets[other_idx].hi
                && nets[other_idx].lo - SEP <= nets[idx].hi
            {
                track = track.max(nets[other_idx].track + 1);
            }
        }
        nets[idx].track = track;
    }
    nets.iter().map(|net| (net.track + 1).max(0) as usize).max().unwrap_or(0)
}

fn rounded_segments(points: &[(f32, f32)]) -> Vec<PathSeg> {
    if points.is_empty() {
        return Vec::new();
    }
    let round = |v: f32| (v * 10.0).round() / 10.0;
    let mut kept = Vec::with_capacity(points.len());
    for (i, &pt) in points.iter().enumerate() {
        if i == 0 || i == points.len() - 1 {
            kept.push(pt);
            continue;
        }
        let (px, py) = points[i - 1];
        let (nx, ny) = points[i + 1];
        if (pt.0 - px).abs() < EPS && (pt.1 - py).abs() < EPS {
            continue;
        }
        let col_x = (px - pt.0).abs() < EPS && (nx - pt.0).abs() < EPS;
        let col_y = (py - pt.1).abs() < EPS && (ny - pt.1).abs() < EPS;
        if !(col_x || col_y) {
            kept.push(pt);
        }
    }
    let mut segs = Vec::with_capacity(kept.len() * 2);
    segs.push(PathSeg::MoveTo(round(kept[0].0), round(kept[0].1)));
    for i in 1..kept.len().saturating_sub(1) {
        let (x0, y0) = kept[i - 1];
        let (x, y) = kept[i];
        let (x1, y1) = kept[i + 1];
        let before = (x - x0).hypot(y - y0);
        let after = (x1 - x).hypot(y1 - y);
        let r = RADIUS.min(before / 2.0).min(after / 2.0);
        if r < EPS {
            segs.push(PathSeg::LineTo(round(x), round(y)));
            continue;
        }
        let sx = x + (x0 - x) / before * r;
        let sy = y + (y0 - y) / before * r;
        let ex = x + (x1 - x) / after * r;
        let ey = y + (y1 - y) / after * r;
        segs.push(PathSeg::LineTo(round(sx), round(sy)));
        segs.push(PathSeg::QuadTo(round(x), round(y), round(ex), round(ey)));
    }
    let &(lx, ly) = kept.last().unwrap();
    segs.push(PathSeg::LineTo(round(lx), round(ly)));
    segs
}

/// 偏移一条走线的所有纵坐标（多连通分量纵向堆叠时使用）。
fn offset_edge(edge: &mut RoutedEdge, dy: f32) {
    if dy == 0.0 {
        return;
    }
    edge.end_y += dy;
    for seg in &mut edge.segments {
        match seg {
            PathSeg::MoveTo(_, y) | PathSeg::LineTo(_, y) => *y += dy,
            PathSeg::QuadTo(_, cy, _, y) => {
                *cy += dy;
                *y += dy;
            }
        }
    }
}

/// 分层拓扑布局 + 正交总线/轨道走线（对应 src/plan_layout.ts layoutPlan + dagre 多泳道分块排版）。
pub fn layout_plan(nodes: &[LayoutNode], edges: &[(String, String)], gap_node: f32, gap_rank: f32) -> PlanLayout {
    let n = nodes.len();
    if n == 0 {
        return PlanLayout::default();
    }
    let id_to_idx: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();

    // 过滤自环与悬空边，并去重
    let mut raw_edges: Vec<(usize, usize)> = Vec::new();
    let mut edge_seen: HashSet<(usize, usize)> = HashSet::new();
    for (from, to) in edges {
        let (Some(&u), Some(&v)) = (id_to_idx.get(from.as_str()), id_to_idx.get(to.as_str())) else {
            continue;
        };
        if u == v || !edge_seen.insert((u, v)) {
            continue;
        }
        raw_edges.push((u, v));
    }

    // 照 dagre 做法按无向连通分量拆泳道，各泳道独立分层与对齐，再紧凑竖排（避免多泳道在全局松弛里互相拉扯撑出巨型空白）。
    let mut undir: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(u, v) in &raw_edges {
        undir[u].push(v);
        undir[v].push(u);
    }
    let mut visited = vec![false; n];
    let mut components: Vec<Vec<usize>> = Vec::new();
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut queue = vec![start];
        let mut comp = Vec::new();
        let mut head = 0;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            comp.push(u);
            for &v in &undir[u] {
                if !visited[v] {
                    visited[v] = true;
                    queue.push(v);
                }
            }
        }
        comp.sort_unstable();
        components.push(comp);
    }

    if components.len() <= 1 {
        let (width, bottom, at, edges) = layout_component(nodes, &raw_edges, gap_node, gap_rank);
        return PlanLayout {
            width,
            height: (bottom + 4.0).ceil(),
            at,
            edges,
        };
    }

    let comp_gap = gap_node + 12.0;
    let mut y_offset = 0.0f32;
    let mut max_width = 0.0f32;
    let mut all_at: HashMap<String, Pos> = HashMap::with_capacity(n);
    let mut all_edges: Vec<RoutedEdge> = Vec::with_capacity(raw_edges.len());

    for comp in components {
        let mut local_of: HashMap<usize, usize> = HashMap::with_capacity(comp.len());
        let mut sub_nodes = Vec::with_capacity(comp.len());
        for (li, &gi) in comp.iter().enumerate() {
            local_of.insert(gi, li);
            sub_nodes.push(nodes[gi].clone());
        }
        let sub_edges: Vec<(usize, usize)> = raw_edges
            .iter()
            .filter_map(|&(u, v)| Some((*local_of.get(&u)?, *local_of.get(&v)?)))
            .collect();
        let (cw, cbottom, cat, cedges) = layout_component(&sub_nodes, &sub_edges, gap_node, gap_rank);
        max_width = max_width.max(cw);
        for (id, mut pos) in cat {
            pos.y += y_offset;
            all_at.insert(id, pos);
        }
        for mut edge in cedges {
            offset_edge(&mut edge, y_offset);
            all_edges.push(edge);
        }
        y_offset += cbottom + comp_gap;
    }

    let total_bottom = (y_offset - comp_gap).max(0.0);
    PlanLayout {
        width: max_width,
        height: (total_bottom + 4.0).ceil(),
        at: all_at,
        edges: all_edges,
    }
}

fn layout_component(
    nodes: &[LayoutNode],
    raw_edges: &[(usize, usize)],
    gap_node: f32,
    gap_rank: f32,
) -> (f32, f32, HashMap<String, Pos>, Vec<RoutedEdge>) {
    let n = nodes.len();
    if n == 0 {
        return (0.0, 0.0, HashMap::new(), Vec::new());
    }

    // DFS 去环，保留 DAG 边与拓扑序
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(u, v) in raw_edges {
        adj[u].push(v);
    }
    let mut state = vec![0u8; n]; // 0 unvisited, 1 visiting, 2 done
    let mut back_edges: HashSet<(usize, usize)> = HashSet::new();
    let mut post_order: Vec<usize> = Vec::with_capacity(n);
    fn dfs(
        u: usize,
        adj: &[Vec<usize>],
        state: &mut [u8],
        back: &mut HashSet<(usize, usize)>,
        post: &mut Vec<usize>,
    ) {
        state[u] = 1;
        for &v in &adj[u] {
            if state[v] == 1 {
                back.insert((u, v));
            } else if state[v] == 0 {
                dfs(v, adj, state, back, post);
            }
        }
        state[u] = 2;
        post.push(u);
    }
    for i in 0..n {
        if state[i] == 0 {
            dfs(i, &adj, &mut state, &mut back_edges, &mut post_order);
        }
    }
    post_order.reverse();

    let dag_edges: Vec<(usize, usize)> = raw_edges.iter().copied().filter(|e| !back_edges.contains(e)).collect();
    let mut dag_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(u, v) in &dag_edges {
        dag_adj[u].push(v);
    }

    // 最长路径分层 + 尽量把前置拉近直接下游
    let mut rank = vec![0usize; n];
    for &u in &post_order {
        for &v in &dag_adj[u] {
            rank[v] = rank[v].max(rank[u] + 1);
        }
    }
    for &u in post_order.iter().rev() {
        if let Some(min_succ) = dag_adj[u].iter().map(|&v| rank[v]).min() {
            if min_succ > rank[u] + 1 && !dag_edges.iter().any(|&(_, to)| to == u) {
                rank[u] = min_succ - 1;
            }
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let num_cols = max_rank + 1;

    // 项：真节点或跨列长边的通道虚拟点
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Item {
        Real(usize),
        Dummy(usize, usize), // (dag_edge_idx, col)
    }
    impl Item {
        fn height(self, nodes: &[LayoutNode]) -> f32 {
            match self {
                Item::Real(i) => nodes[i].h,
                Item::Dummy(_, _) => CORRIDOR_H,
            }
        }
    }

    let mut cols: Vec<Vec<Item>> = vec![Vec::new(); num_cols];
    for i in 0..n {
        cols[rank[i]].push(Item::Real(i));
    }
    // 为跨列边插入虚拟通道点
    let mut edge_dummies: Vec<Vec<(usize, Item)>> = vec![Vec::new(); dag_edges.len()];
    for (ei, &(u, v)) in dag_edges.iter().enumerate() {
        if rank[v] > rank[u] + 1 {
            for c in (rank[u] + 1)..rank[v] {
                let d = Item::Dummy(ei, c);
                cols[c].push(d);
                edge_dummies[ei].push((c, d));
            }
        }
    }

    // 建邻接表（跨列按相邻列拆段）
    let mut prev_of: HashMap<Item, Vec<Item>> = HashMap::new();
    let mut next_of: HashMap<Item, Vec<Item>> = HashMap::new();
    for (ei, &(u, v)) in dag_edges.iter().enumerate() {
        let mut chain = Vec::new();
        chain.push(Item::Real(u));
        for &(_, d) in &edge_dummies[ei] {
            chain.push(d);
        }
        chain.push(Item::Real(v));
        for w in chain.windows(2) {
            next_of.entry(w[0]).or_default().push(w[1]);
            prev_of.entry(w[1]).or_default().push(w[0]);
        }
    }

    // 重心法减少列内交叉（往返 6 轮）
    for _ in 0..6 {
        for c in 1..num_cols {
            let pos_prev: HashMap<Item, usize> = cols[c - 1].iter().enumerate().map(|(i, &it)| (it, i)).collect();
            let orig: HashMap<Item, usize> = cols[c].iter().enumerate().map(|(i, &it)| (it, i)).collect();
            cols[c].sort_by(|a, b| {
                let bary = |it: &Item| -> f32 {
                    let ps: Vec<usize> = prev_of
                        .get(it)
                        .into_iter()
                        .flatten()
                        .filter_map(|p| pos_prev.get(p).copied())
                        .collect();
                    if ps.is_empty() {
                        orig[it] as f32
                    } else {
                        ps.iter().sum::<usize>() as f32 / ps.len() as f32
                    }
                };
                bary(a).partial_cmp(&bary(b)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| orig[a].cmp(&orig[b]))
            });
        }
        for c in (0..num_cols.saturating_sub(1)).rev() {
            let pos_next: HashMap<Item, usize> = cols[c + 1].iter().enumerate().map(|(i, &it)| (it, i)).collect();
            let orig: HashMap<Item, usize> = cols[c].iter().enumerate().map(|(i, &it)| (it, i)).collect();
            cols[c].sort_by(|a, b| {
                let bary = |it: &Item| -> f32 {
                    let ns: Vec<usize> = next_of
                        .get(it)
                        .into_iter()
                        .flatten()
                        .filter_map(|nx| pos_next.get(nx).copied())
                        .collect();
                    if ns.is_empty() {
                        orig[it] as f32
                    } else {
                        ns.iter().sum::<usize>() as f32 / ns.len() as f32
                    }
                };
                bary(a).partial_cmp(&bary(b)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| orig[a].cmp(&orig[b]))
            });
        }
    }

    // Y 坐标初始化（每列居中叠放）+ 邻接对齐松弛
    let col_total_h: Vec<f32> = cols
        .iter()
        .map(|col| {
            let sum: f32 = col.iter().map(|it| it.height(nodes)).sum();
            sum + gap_node * col.len().saturating_sub(1) as f32
        })
        .collect();
    let max_col_h = col_total_h.iter().copied().fold(0.0f32, f32::max);

    let mut centre_y: HashMap<Item, f32> = HashMap::new();
    for (c, col) in cols.iter().enumerate() {
        let mut y = (max_col_h - col_total_h[c]) / 2.0;
        for &it in col {
            let h = it.height(nodes);
            centre_y.insert(it, y + h / 2.0);
            y += h + gap_node;
        }
    }
    // 对齐松弛：对称块合并消除重叠，把节点往邻居平均 Y 拉近并保持上下对称无漂移
    let relax_col = |col: &[Item], cy: &mut HashMap<Item, f32>, neighbors: &HashMap<Item, Vec<Item>>| {
        if col.is_empty() {
            return;
        }
        struct Block {
            start: usize,
            end: usize,
            sum_c: f32,
            weight: f32,
            span: f32,
        }
        let mut blocks: Vec<Block> = Vec::with_capacity(col.len());
        for (i, &it) in col.iter().enumerate() {
            let ys: Vec<f32> = neighbors.get(&it).into_iter().flatten().filter_map(|nb| cy.get(nb).copied()).collect();
            let desired_c = if ys.is_empty() {
                cy[&it]
            } else {
                ys.iter().sum::<f32>() / ys.len() as f32
            };
            blocks.push(Block {
                start: i,
                end: i + 1,
                sum_c: desired_c,
                weight: 1.0,
                span: it.height(nodes),
            });
            while blocks.len() >= 2 {
                let last_idx = blocks.len() - 1;
                let prev_c = blocks[last_idx - 1].sum_c / blocks[last_idx - 1].weight;
                let prev_bot = prev_c + blocks[last_idx - 1].span * 0.5;
                let cur_c = blocks[last_idx].sum_c / blocks[last_idx].weight;
                let cur_top = cur_c - blocks[last_idx].span * 0.5;
                if prev_bot + gap_node <= cur_top {
                    break;
                }
                let cur = blocks.pop().unwrap();
                let prev = blocks.last_mut().unwrap();
                prev.end = cur.end;
                prev.sum_c += cur.sum_c;
                prev.weight += cur.weight;
                prev.span += gap_node + cur.span;
            }
        }
        for b in blocks {
            let center = b.sum_c / b.weight;
            let mut y = center - b.span * 0.5;
            for &it in &col[b.start..b.end] {
                let h = it.height(nodes);
                cy.insert(it, y + h * 0.5);
                y += h + gap_node;
            }
        }
    };
    for _ in 0..4 {
        for c in 1..num_cols {
            relax_col(&cols[c], &mut centre_y, &prev_of);
        }
        for c in (0..num_cols.saturating_sub(1)).rev() {
            relax_col(&cols[c], &mut centre_y, &next_of);
        }
    }
    // 归一化使最顶上边界 >= 0
    let min_top = cols
        .iter()
        .flatten()
        .map(|&it| centre_y[&it] - it.height(nodes) / 2.0)
        .fold(f32::INFINITY, f32::min);
    if min_top.is_finite() {
        for val in centre_y.values_mut() {
            *val -= min_top;
        }
    }

    let wide: Vec<f32> = cols
        .iter()
        .map(|col| {
            col.iter()
                .filter_map(|it| match it {
                    Item::Real(i) => Some(nodes[*i].w),
                    Item::Dummy(_, _) => None,
                })
                .fold(0.0f32, f32::max)
        })
        .collect();

    struct Route {
        from: usize,
        to: usize,
        first: usize,
        last: usize,
        corridor: HashMap<usize, f32>,
        port: f32,
        net_refs: Vec<(usize, usize)>, // (gutter_idx, net_idx_in_gutter)
    }

    let mut routes: Vec<Route> = Vec::new();
    for (ei, &(u, v)) in dag_edges.iter().enumerate() {
        let first = rank[u];
        let last = rank[v];
        if last <= first {
            continue;
        }
        let mut corridor = HashMap::new();
        for c in (first + 1)..last {
            let cy = centre_y[&Item::Dummy(ei, c)];
            corridor.insert(c, cy);
        }
        routes.push(Route {
            from: u,
            to: v,
            first,
            last,
            corridor,
            port: centre_y[&Item::Real(v)],
            net_refs: Vec::new(),
        });
    }

    // 入口排序与间距分配（PORT_EDGE / PORT_GAP）
    let arrival = |r: &Route| -> f32 {
        if r.last - 1 == r.first {
            centre_y[&Item::Real(r.from)]
        } else {
            r.corridor[&(r.last - 1)]
        }
    };
    for node_idx in 0..n {
        let mut incoming: Vec<usize> = (0..routes.len()).filter(|&ri| routes[ri].to == node_idx).collect();
        if incoming.is_empty() {
            continue;
        }
        incoming.sort_by(|&a, &b| {
            arrival(&routes[a])
                .partial_cmp(&arrival(&routes[b]))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    centre_y[&Item::Real(routes[a].from)]
                        .partial_cmp(&centre_y[&Item::Real(routes[b].from)])
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        let cy = centre_y[&Item::Real(node_idx)];
        let top = cy - nodes[node_idx].h / 2.0 + PORT_EDGE;
        let bottom = cy + nodes[node_idx].h / 2.0 - PORT_EDGE;
        let step = if incoming.len() > 1 {
            PORT_GAP.min((bottom - top).max(0.0) / (incoming.len() - 1) as f32)
        } else {
            0.0
        };
        let mut ports: Vec<f32> = incoming
            .iter()
            .map(|&ri| arrival(&routes[ri]).max(top).min(bottom))
            .collect();
        for i in 1..ports.len() {
            ports[i] = ports[i].max(ports[i - 1] + step);
        }
        for i in (0..ports.len()).rev() {
            let cap = if i == ports.len() - 1 { bottom } else { ports[i + 1] - step };
            ports[i] = ports[i].min(cap);
        }
        for (k, &ri) in incoming.iter().enumerate() {
            routes[ri].port = ports[k];
        }
    }

    // 每个空当里的竖线段；同一步出线合成一根总线
    let mut gutters: Vec<Vec<Net>> = vec![Vec::new(); num_cols.saturating_sub(1)];
    let mut buses: HashMap<usize, usize> = HashMap::new(); // from -> net_idx in gutters[first]
    for route in &mut routes {
        for g in route.first..route.last {
            let left = if g == route.first {
                centre_y[&Item::Real(route.from)]
            } else {
                route.corridor[&g]
            };
            let right = if g == route.last - 1 {
                route.port
            } else {
                route.corridor[&(g + 1)]
            };
            let net_idx = if g == route.first {
                if let Some(&idx) = buses.get(&route.from) {
                    idx
                } else {
                    let idx = gutters[g].len();
                    gutters[g].push(Net { lefts: vec![left], rights: Vec::new(), lo: left, hi: left, track: -1 });
                    buses.insert(route.from, idx);
                    idx
                }
            } else {
                let idx = gutters[g].len();
                gutters[g].push(Net { lefts: vec![left], rights: Vec::new(), lo: left, hi: left, track: -1 });
                idx
            };
            let net = &mut gutters[g][net_idx];
            net.rights.push(right);
            net.lo = net.lo.min(right);
            net.hi = net.hi.max(right);
            route.net_refs.push((g, net_idx));
        }
    }

    let widths: Vec<f32> = gutters
        .iter_mut()
        .map(|nets| {
            let tracks = arrange(nets);
            if tracks > 0 {
                gap_rank.max(2.0 * PAD + (tracks - 1) as f32 * TRACK)
            } else {
                gap_rank
            }
        })
        .collect();

    let mut lefts = Vec::with_capacity(num_cols);
    for c in 0..num_cols {
        lefts.push(if c == 0 { 0.0 } else { lefts[c - 1] + wide[c - 1] + widths[c - 1] });
    }

    let gutter_tracks: Vec<usize> = gutters
        .iter()
        .map(|nets| nets.iter().map(|n| (n.track + 1).max(0) as usize).max().unwrap_or(0))
        .collect();

    let track_x = |g: usize, net_idx: usize| -> f32 {
        let tracks = gutter_tracks[g];
        let start = lefts[g] + wide[g] + (widths[g] - tracks.saturating_sub(1) as f32 * TRACK) / 2.0;
        start + gutters[g][net_idx].track.max(0) as f32 * TRACK
    };

    let mut at: HashMap<String, Pos> = HashMap::with_capacity(n);
    let mut at_idx: Vec<Pos> = Vec::with_capacity(n);
    for i in 0..n {
        let c = rank[i];
        let pos = Pos {
            x: lefts[c] + (wide[c] - nodes[i].w) / 2.0,
            y: centre_y[&Item::Real(i)] - nodes[i].h / 2.0,
        };
        at.insert(nodes[i].id.clone(), pos);
        at_idx.push(pos);
    }

    let mut bottom = at_idx
        .iter()
        .enumerate()
        .map(|(i, p)| p.y + nodes[i].h)
        .fold(0.0f32, f32::max);

    let mut routed_edges = Vec::with_capacity(routes.len());
    for route in &routes {
        let source = at_idx[route.from];
        let target = at_idx[route.to];
        let mut pts = Vec::new();
        pts.push((source.x + nodes[route.from].w, centre_y[&Item::Real(route.from)]));
        for (k, &(g, net_idx)) in route.net_refs.iter().enumerate() {
            let left = if k == 0 {
                centre_y[&Item::Real(route.from)]
            } else {
                route.corridor[&g]
            };
            let right = if g == route.last - 1 {
                route.port
            } else {
                route.corridor[&(g + 1)]
            };
            if !gutters[g][net_idx].vertical() {
                continue;
            }
            let x = track_x(g, net_idx);
            pts.push((x, left));
            pts.push((x, right));
        }
        let end_x = target.x - 1.0;
        let end_y = route.port;
        pts.push((end_x, end_y));
        for &(_, y) in &pts {
            bottom = bottom.max(y);
        }
        routed_edges.push(RoutedEdge {
            from: nodes[route.from].id.clone(),
            to: nodes[route.to].id.clone(),
            segments: rounded_segments(&pts),
            end_x,
            end_y,
        });
    }

    let width = if lefts.is_empty() {
        0.0
    } else {
        lefts[num_cols - 1] + wide[num_cols - 1]
    };

    (width, bottom, at, routed_edges)
}

// ---------------- 状态、视图与交互 ----------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    Auto,
    Fit,
    Manual,
}

#[derive(Clone, Copy, Debug)]
pub struct DragState {
    start_x: f32,
    start_y: f32,
    start_pan_x: f32,
    start_pan_y: f32,
    moved: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ZoomGlide {
    pub from_scale: f32,
    pub to_scale: f32,
    pub from_pan_x: f32,
    pub from_pan_y: f32,
    pub to_pan_x: f32,
    pub to_pan_y: f32,
    pub start: Instant,
}

pub struct PlanGraphState {
    pub filter: String,
    pub pick: Option<i64>,
    pub show_history: Option<i64>,
    pub history_open: bool,
    pub hovered: Option<i64>,
    pub raw_hovered: Option<i64>,
    pub tip_node: Option<i64>,
    pub stage_hovered: bool,
    pub trace_seq: u64,
    pub tip_seq: u64,
    pub hover_lift: Option<(i64, Instant)>,
    pub spin_start: Instant,
    pub view_key: String,
    pub mode: ViewMode,
    pub scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub pan_initialized: bool,
    pub glide: Option<ZoomGlide>,
    pub cached_layout: Option<(String, PlanLayout)>,
    pub stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub tip_measured: Rc<Cell<Option<(i64, f32, f32)>>>,
    pub history_trig_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub history_menu_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub drag: Option<DragState>,
    pub suppress_click: bool,
}

impl Default for PlanGraphState {
    fn default() -> Self {
        Self {
            filter: String::new(),
            pick: None,
            show_history: None,
            history_open: false,
            hovered: None,
            raw_hovered: None,
            tip_node: None,
            stage_hovered: false,
            trace_seq: 0,
            tip_seq: 0,
            hover_lift: None,
            spin_start: Instant::now(),
            view_key: String::new(),
            mode: ViewMode::Auto,
            scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            pan_initialized: false,
            glide: None,
            cached_layout: None,
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
            tip_measured: Rc::new(Cell::new(None)),
            history_trig_bounds: Rc::new(Cell::new(Bounds::default())),
            history_menu_bounds: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            suppress_click: false,
        }
    }
}

/// 链路追踪防闪烁延迟：进入节点 160ms、移到画布空白 240ms、离开画布 120ms（project_brain_jobs.ts:242-254）。
pub fn trace_delay_ms(entering_node: bool, on_canvas: bool) -> u64 {
    if entering_node {
        160
    } else if on_canvas {
        240
    } else {
        120
    }
}

/// 计算点击节点或前置依赖胶囊时把节点平滑挪回画布视口内（四周留 28px）所需的平移偏移。
pub fn reveal_pan_for_node(
    node_x: f32,
    node_y: f32,
    node_w: f32,
    node_h: f32,
    scale: f32,
    pan_x: f32,
    pan_y: f32,
    stage_w: f32,
    stage_h: f32,
) -> (f32, f32) {
    const EDGE_PAD: f32 = 28.0;
    let sx = pan_x + node_x * scale;
    let sy = pan_y + node_y * scale;
    let sw = node_w * scale;
    let sh = node_h * scale;
    let mut nx = pan_x;
    let mut ny = pan_y;
    if sw + EDGE_PAD * 2.0 > stage_w {
        nx = stage_w * 0.5 - (node_x + node_w * 0.5) * scale;
    } else if sx < EDGE_PAD {
        nx += EDGE_PAD - sx;
    } else if sx + sw > stage_w - EDGE_PAD {
        nx -= (sx + sw) - (stage_w - EDGE_PAD);
    }
    if sh + EDGE_PAD * 2.0 > stage_h {
        ny = stage_h * 0.5 - (node_y + node_h * 0.5) * scale;
    } else if sy < EDGE_PAD {
        ny += EDGE_PAD - sy;
    } else if sy + sh > stage_h - EDGE_PAD {
        ny -= (sy + sh) - (stage_h - EDGE_PAD);
    }
    (nx, ny)
}

pub fn steps_signature(nodes: &[LayoutNode], edges: &[(String, String)]) -> String {
    let mut s = String::new();
    for n in nodes {
        s.push_str(&n.id);
        s.push(';');
    }
    s.push('|');
    for (a, b) in edges {
        s.push_str(a);
        s.push('>');
        s.push_str(b);
        s.push(';');
    }
    s
}

/// 按字符宽估算折行并截断到最多 `max_lines` 行，返回 `(文本, 是否发生截断)`。
pub fn clamp_title_lines(text: &str, max_lines: usize, line_units: f32) -> (String, bool) {
    if max_lines == 0 {
        return (String::new(), !text.is_empty());
    }
    let char_unit = |ch: char| -> f32 {
        if ch.is_ascii() { 0.58 } else { 1.0 }
    };
    let cap = line_units.max(3.0);
    let mut lines: Vec<String> = vec![String::new()];
    let mut cur_w = 0.0f32;
    let mut truncated = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\n' {
            if lines.len() >= max_lines {
                truncated = chars.peek().is_some();
                break;
            }
            lines.push(String::new());
            cur_w = 0.0;
            continue;
        }
        let w = char_unit(ch);
        if cur_w + w > cap && !lines.last().unwrap().is_empty() {
            if lines.len() >= max_lines {
                truncated = true;
                break;
            }
            lines.push(String::new());
            cur_w = 0.0;
        }
        lines.last_mut().unwrap().push(ch);
        cur_w += w;
    }
    if truncated {
        if let Some(last) = lines.last_mut() {
            last.pop();
            last.push('…');
        }
    }
    (lines.join("\n"), truncated)
}

pub fn should_show_plan_tip(
    scale: f32,
    title_truncated: bool,
    foot_text: &str,
    foot_avail_units: f32,
    held: usize,
) -> bool {
    if scale < 0.85 || title_truncated || (held > 0 && scale < 0.85) {
        return true;
    }
    let foot_units: f32 = foot_text.chars().map(|c| if c.is_ascii() { 0.58 } else { 1.0 }).sum();
    let held_reserve = if held > 0 { 6.5 } else { 0.0 };
    foot_units + held_reserve > foot_avail_units.max(4.0)
}

/// 照 Tauri `project_brain_jobs.ts:347-349` 计算计划流程图悬停提示气泡的窗口坐标：
/// - 水平居中于节点并夹在窗口左右各 8px 内；
/// - 上方放得下（`node_top - tip_h - 8 >= 4`）放节点上方 8px，否则放节点下方 8px。
/// 返回 `(left, top, placed_above)`。
pub fn plan_tip_placement(
    node_left: f32,
    node_top: f32,
    node_w: f32,
    node_h: f32,
    tip_w: f32,
    tip_h: f32,
    win_w: f32,
) -> (f32, f32, bool) {
    let left = (node_left + node_w * 0.5 - tip_w * 0.5).clamp(8.0, (win_w - tip_w - 8.0).max(8.0));
    let above = node_top - tip_h - 8.0;
    if above >= 4.0 {
        (left, above, true)
    } else {
        (left, node_top + node_h + 8.0, false)
    }
}

/// 气泡首帧（`canvas` 实测宽高落盘前）的尺寸估算，避免首帧闪烁或错位。
fn estimate_plan_tip_size(head: &str, foot: &str, max_w: f32) -> (f32, f32) {
    let text_units = |s: &str| -> f32 {
        s.chars().map(|c| if c.is_ascii() { 0.58 } else { 1.0 }).sum()
    };
    let head_w = text_units(head) * 12.5;
    let foot_w = if foot.is_empty() { 0.0 } else { text_units(foot) * 11.5 };
    let inner_cap = (max_w - 24.0).max(80.0);
    let inner_w = head_w.max(foot_w).min(inner_cap).max(40.0);
    let head_lines = (head_w / inner_w).ceil().max(1.0);
    let foot_lines = if foot.is_empty() { 0.0 } else { (foot_w / inner_w).ceil().max(1.0) };
    let h = 18.0 + head_lines * 19.0 + if foot.is_empty() { 0.0 } else { 3.0 + foot_lines * 18.5 };
    ((inner_w + 24.0).min(max_w), h)
}

fn step_note_non_empty(step: &PlanStep) -> Option<&str> {
    step.note.as_deref().filter(|s| !s.is_empty())
}

fn flatten_edge_points(edge: &RoutedEdge, ox: f32, oy: f32, scale: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::new();
    let mut cur = (0.0f32, 0.0f32);
    for seg in &edge.segments {
        match *seg {
            PathSeg::MoveTo(x, y) => {
                cur = (ox + x * scale, oy + y * scale);
                pts.push(cur);
            }
            PathSeg::LineTo(x, y) => {
                cur = (ox + x * scale, oy + y * scale);
                pts.push(cur);
            }
            PathSeg::QuadTo(cx, cy, x, y) => {
                let p0 = cur;
                let pc = (ox + cx * scale, oy + cy * scale);
                let p1 = (ox + x * scale, oy + y * scale);
                const SUBS: usize = 8;
                for s in 1..=SUBS {
                    let t = s as f32 / SUBS as f32;
                    let u = 1.0 - t;
                    pts.push((
                        u * u * p0.0 + 2.0 * u * t * pc.0 + t * t * p1.0,
                        u * u * p0.1 + 2.0 * u * t * pc.1 + t * t * p1.1,
                    ));
                }
                cur = p1;
            }
        }
    }
    pts
}

/// 把折线按 `(dash, gap, phase)` 切成流动虚线段。
/// 直接按整数周期索引 `[k * cycle + shift, k * cycle + shift + dash]` 与每条子段求交，
/// 彻底避免 `f32` 边界舍入导致 `phase_pos == dash - 1 ULP`、`local + step == local` 的死循环爆内存。
fn flowing_edge_dashes(
    pts: &[(f32, f32)],
    dash: f32,
    gap: f32,
    phase: f32,
) -> Vec<((f32, f32), (f32, f32))> {
    if pts.len() < 2 || !dash.is_finite() || !gap.is_finite() || !phase.is_finite() {
        return Vec::new();
    }
    let dash = (dash as f64).max(0.5);
    let gap = (gap as f64).max(0.5);
    let cycle = (dash + gap).max(2.0);
    let shift = (phase as f64).rem_euclid(cycle);

    const MAX_DASHES_PER_SEG: i64 = 100_000;
    let mut out = Vec::new();
    let mut dist = 0.0f64;
    for pair in pts.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            continue;
        }
        let dx = (x1 - x0) as f64;
        let dy = (y1 - y0) as f64;
        let len = dx.hypot(dy);
        if !len.is_finite() || len < 0.01 {
            continue;
        }
        let seg_start = dist;
        let seg_end = dist + len;
        let k_start = ((seg_start - shift - dash) / cycle).floor() as i64;
        let k_end = ((seg_end - shift) / cycle).floor() as i64 + 1;
        if k_end >= k_start && (k_end - k_start) <= MAX_DASHES_PER_SEG {
            for k in k_start..=k_end {
                let d0 = (k as f64 * cycle + shift).max(seg_start);
                let d1 = (k as f64 * cycle + shift + dash).min(seg_end);
                if d1 - d0 <= 1e-4 {
                    continue;
                }
                let t0 = (d0 - seg_start) / len;
                let t1 = (d1 - seg_start) / len;
                out.push((
                    ((x0 as f64 + dx * t0) as f32, (y0 as f64 + dy * t0) as f32),
                    ((x0 as f64 + dx * t1) as f32, (y0 as f64 + dy * t1) as f32),
                ));
            }
        }
        dist = seg_end;
    }
    out
}

fn paint_flowing_edge(
    window: &mut Window,
    edge: &RoutedEdge,
    ox: f32,
    oy: f32,
    scale: f32,
    stroke_w: f32,
    color: Hsla,
    dash: f32,
    gap: f32,
    phase: f32,
) {
    let pts = flatten_edge_points(edge, ox, oy, scale);
    let dashes = flowing_edge_dashes(&pts, dash, gap, phase);
    if dashes.is_empty() {
        return;
    }
    let mut pb = PathBuilder::stroke(px(stroke_w));
    for ((x0, y0), (x1, y1)) in dashes {
        pb.move_to(point(px(x0), px(y0)));
        pb.line_to(point(px(x1), px(y1)));
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_doing_spin_ring(radius: f32, spin_t: f32) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = f32::from(bounds.origin.x) + 0.5;
            let y = f32::from(bounds.origin.y) + 0.5;
            let w = (f32::from(bounds.size.width) - 1.0).max(2.0);
            let h = (f32::from(bounds.size.height) - 1.0).max(2.0);
            let r = radius.min(w * 0.45).min(h * 0.45);
            const SAMPLES: usize = 64;
            let corner = std::f32::consts::FRAC_PI_2 * r;
            let straight_x = (w - 2.0 * r).max(0.0);
            let straight_y = (h - 2.0 * r).max(0.0);
            let perim = (2.0 * (straight_x + straight_y) + 4.0 * corner).max(1.0);
            let point_at = |d: f32| -> (f32, f32) {
                let mut d = d.rem_euclid(perim);
                if d <= straight_x {
                    return (x + r + d, y);
                }
                d -= straight_x;
                if d <= corner {
                    let a = -std::f32::consts::FRAC_PI_2 + (d / corner.max(0.01)) * std::f32::consts::FRAC_PI_2;
                    return (x + w - r + r * a.cos(), y + r + r * a.sin());
                }
                d -= corner;
                if d <= straight_y {
                    return (x + w, y + r + d);
                }
                d -= straight_y;
                if d <= corner {
                    let a = (d / corner.max(0.01)) * std::f32::consts::FRAC_PI_2;
                    return (x + w - r + r * a.cos(), y + h - r + r * a.sin());
                }
                d -= corner;
                if d <= straight_x {
                    return (x + w - r - d, y + h);
                }
                d -= straight_x;
                if d <= corner {
                    let a = std::f32::consts::FRAC_PI_2 + (d / corner.max(0.01)) * std::f32::consts::FRAC_PI_2;
                    return (x + r + r * a.cos(), y + h - r + r * a.sin());
                }
                d -= corner;
                if d <= straight_y {
                    return (x, y + h - r - d);
                }
                d -= straight_y;
                let a = std::f32::consts::PI + (d / corner.max(0.01)) * std::f32::consts::FRAC_PI_2;
                (x + r + r * a.cos(), y + r + r * a.sin())
            };
            let arc_len = perim * 0.28;
            let head = spin_t * perim;
            let mut pb = PathBuilder::stroke(px(1.8));
            for i in 0..=SAMPLES {
                let (px_, py_) = point_at(head + arc_len * (i as f32 / SAMPLES as f32));
                if i == 0 {
                    pb.move_to(point(px(px_), px(py_)));
                } else {
                    pb.line_to(point(px(px_), px(py_)));
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, rgba(0x4a9f7bd9));
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// 等用户答问题、或负责人就是用户的等待，都算「等你」（project_brain_jobs.ts stepKind）。
pub fn step_kind(step: &PlanStep) -> &str {
    if step.status == "waiting" && (step.wait_key.is_some() || step.owner.as_deref() == Some("你")) {
        "you"
    } else {
        step.status.as_str()
    }
}

pub fn step_look(kind: &str) -> (&'static str, &'static str, u32) {
    match kind {
        "doing" => ("●", "进行中", 0x4a9f7bff),
        "review" => ("◐", "待审核", 0x6c86b6ff),
        "you" => ("⏸", "待你处理", 0xb5873aff),
        "waiting" => ("⏸", "等待中", 0x7f86a3ff),
        "done" => ("✓", "已完成", 0x7f74b4ff),
        _ => ("○", "未开始", 0x666d8cff),
    }
}

/// 不选分类时，做完又不卡任何没做完步骤的收起来；选「全部」或「已完成」或全做完时都摆出来。
pub fn visible_steps<'a>(all: &'a [PlanStep], filter: &str) -> (Vec<&'a PlanStep>, usize) {
    let all_done = !all.is_empty() && all.iter().all(|s| s.status == "done");
    if filter == "all" || filter == "done" || all_done {
        return (all.iter().collect(), 0);
    }
    let feeds = |id: i64| all.iter().any(|next| next.depends.contains(&id) && next.status != "done");
    let mut visible = Vec::new();
    let mut folded = 0usize;
    for s in all {
        if s.status == "done" && !feeds(s.id) {
            folded += 1;
        } else {
            visible.push(s);
        }
    }
    (visible, folded)
}

/// 阻塞数：后面还没做完的步骤，全都要等它。
pub fn blocked_count(steps: &[PlanStep], id: i64) -> usize {
    fn visit(steps: &[PlanStep], id: i64, seen: &mut HashSet<i64>) {
        for next in steps {
            if next.depends.contains(&id) && next.status != "done" && seen.insert(next.id) {
                visit(steps, next.id, seen);
            }
        }
    }
    let mut seen = HashSet::new();
    visit(steps, id, &mut seen);
    seen.len()
}

fn trace_chain(edges: &[RoutedEdge], start: &str) -> (HashSet<String>, HashSet<(String, String)>) {
    let mut nodes = HashSet::from([start.to_string()]);
    let mut paths = HashSet::new();
    for up in [true, false] {
        let mut queue = vec![start.to_string()];
        while let Some(id) = queue.pop() {
            for edge in edges {
                let matches = if up { edge.to == id } else { edge.from == id };
                if matches {
                    let next = if up { &edge.from } else { &edge.to };
                    paths.insert((edge.from.clone(), edge.to.clone()));
                    if nodes.insert(next.clone()) {
                        queue.push(next.clone());
                    }
                }
            }
        }
    }
    (nodes, paths)
}

fn tint_tone(tone: u32, pct: f32, white_alpha: f32) -> Hsla {
    let base: Hsla = rgba(tone).into();
    crate::inquiries::mix_btn_white(base, pct, white_alpha)
}

impl Hub {
    fn fit_scale_for(&self, graph_w: f32, graph_h: f32) -> f32 {
        let b = self.brain_jobs.plan.stage_bounds.get();
        let vw = f32::from(b.size.width).max(320.0);
        let pad = 24.0;
        let tall = 520.0;
        let fits = (vw - pad).max(60.0) / graph_w.max(1.0);
        let fits_h = (tall - pad).max(60.0) / graph_h.max(1.0);
        fits.min(fits_h).min(1.0).max(ZOOM_MIN)
    }

    fn auto_scale_for(&self, graph_w: f32, graph_h: f32) -> f32 {
        self.fit_scale_for(graph_w, graph_h).max(0.6)
    }

    fn start_glide(
        &mut self,
        to_scale: f32,
        to_pan_x: f32,
        to_pan_y: f32,
        cx: &mut Context<Self>,
    ) {
        self.brain_jobs.plan.glide = Some(ZoomGlide {
            from_scale: self.brain_jobs.plan.scale,
            to_scale,
            from_pan_x: self.brain_jobs.plan.pan_x,
            from_pan_y: self.brain_jobs.plan.pan_y,
            to_pan_x,
            to_pan_y,
            start: Instant::now(),
        });
        cx.notify();
    }

    fn zoom_at(&mut self, next_scale: f32, cursor_x: f32, cursor_y: f32, animate: bool, cx: &mut Context<Self>) {
        self.hide_plan_tip();
        let next = next_scale.clamp(ZOOM_MIN, ZOOM_MAX);
        let old = self.brain_jobs.plan.scale.max(0.01);
        let b = self.brain_jobs.plan.stage_bounds.get();
        let lx = cursor_x - f32::from(b.origin.x);
        let ly = cursor_y - f32::from(b.origin.y);
        let gx = (lx - self.brain_jobs.plan.pan_x) / old;
        let gy = (ly - self.brain_jobs.plan.pan_y) / old;
        let target_x = lx - gx * next;
        let target_y = ly - gy * next;
        if animate {
            self.start_glide(next, target_x, target_y, cx);
        } else {
            self.brain_jobs.plan.glide = None;
            self.brain_jobs.plan.scale = next;
            self.brain_jobs.plan.pan_x = target_x;
            self.brain_jobs.plan.pan_y = target_y;
            self.brain_jobs.plan.pan_initialized = true;
            cx.notify();
        }
    }

    fn zoom_center(&mut self, next_scale: f32, mode: ViewMode, graph_w: f32, graph_h: f32, cx: &mut Context<Self>) {
        self.hide_plan_tip();
        let next = next_scale.clamp(ZOOM_MIN, ZOOM_MAX);
        self.brain_jobs.plan.mode = mode;
        self.brain_jobs.plan.pan_initialized = true;
        let b = self.brain_jobs.plan.stage_bounds.get();
        let vw = f32::from(b.size.width).max(320.0);
        let vh = f32::from(b.size.height).max(150.0);
        if mode == ViewMode::Fit {
            let tx = ((vw - graph_w * next) / 2.0).max(12.0);
            let ty = ((vh - graph_h * next) / 2.0).max(12.0);
            self.start_glide(next, tx, ty, cx);
        } else {
            let cx_pt = f32::from(b.origin.x) + vw / 2.0;
            let cy_pt = f32::from(b.origin.y) + vh / 2.0;
            self.zoom_at(next, cx_pt, cy_pt, true, cx);
        }
    }

    fn reveal_plan_node(&mut self, step_id: i64, layout: &PlanLayout) {
        let Some(pos) = layout.at.get(&step_id.to_string()) else {
            return;
        };
        let b = self.brain_jobs.plan.stage_bounds.get();
        let stage_w = f32::from(b.size.width);
        let stage_h = f32::from(b.size.height);
        if stage_w <= 1.0 || stage_h <= 1.0 {
            return;
        }
        let scale = self.brain_jobs.plan.scale;
        let (nx, ny) = reveal_pan_for_node(
            pos.x,
            pos.y,
            NODE_W,
            NODE_H,
            scale,
            self.brain_jobs.plan.pan_x,
            self.brain_jobs.plan.pan_y,
            stage_w,
            stage_h,
        );
        self.brain_jobs.plan.glide = None;
        self.brain_jobs.plan.pan_x = nx;
        self.brain_jobs.plan.pan_y = ny;
        self.brain_jobs.plan.pan_initialized = true;
    }

    fn schedule_plan_trace(&mut self, target: Option<i64>, delay_ms: u64, cx: &mut Context<Self>) {
        self.brain_jobs.plan.trace_seq = self.brain_jobs.plan.trace_seq.wrapping_add(1);
        let seq = self.brain_jobs.plan.trace_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
            let _ = this.update(cx, |this, cx| {
                if this.brain_jobs.plan.trace_seq == seq && this.brain_jobs.plan.hovered != target {
                    this.brain_jobs.plan.hovered = target;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 立即隐藏计划流程图悬停提示并取消待触发的 350ms 定时器（拖动、缩放、滚动页面时调用）。
    pub fn hide_plan_tip(&mut self) -> bool {
        self.brain_jobs.plan.tip_seq = self.brain_jobs.plan.tip_seq.wrapping_add(1);
        self.brain_jobs.plan.tip_measured.set(None);
        if self.brain_jobs.plan.tip_node.take().is_some() {
            self.motion.close_fold("plan-tip");
            true
        } else {
            false
        }
    }

    fn schedule_plan_tip(&mut self, target: Option<i64>, cx: &mut Context<Self>) {
        self.hide_plan_tip();
        let seq = self.brain_jobs.plan.tip_seq;
        let Some(id) = target else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                if this.brain_jobs.plan.tip_seq == seq && this.brain_jobs.plan.raw_hovered == Some(id) {
                    this.brain_jobs.plan.tip_node = Some(id);
                    this.motion.open_fold("plan-tip");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 渲染计划流程图区块（对应 planSection + planFlow）。
    pub fn render_plan_section(&mut self, overview: &BrainOverview, group: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let old = self
            .brain_jobs
            .plan
            .show_history
            .and_then(|id| overview.history.iter().find(|h| h.id == id));
        let all_steps: &[PlanStep] = old.map(|h| h.steps.as_slice()).unwrap_or(&overview.steps);

        let key = format!("{group}|{}", self.brain_jobs.plan.show_history.map_or(String::new(), |v| v.to_string()));
        if self.brain_jobs.plan.view_key != key {
            self.brain_jobs.plan.view_key = key;
            self.brain_jobs.plan.mode = ViewMode::Auto;
            self.brain_jobs.plan.pan_x = 12.0;
            self.brain_jobs.plan.pan_y = 12.0;
            self.brain_jobs.plan.pan_initialized = false;
            self.brain_jobs.plan.glide = None;
            self.brain_jobs.plan.hovered = None;
            self.brain_jobs.plan.raw_hovered = None;
            self.hide_plan_tip();
            self.brain_jobs.plan.hover_lift = None;
        }

        let has_history = !overview.history.is_empty();
        if all_steps.is_empty() && !has_history {
            return div().into_any_element();
        }

        let count_kind = |kind: &str| all_steps.iter().filter(|s| step_kind(s) == kind).count();
        let glance = if all_steps.is_empty() {
            "当前没有计划".to_string()
        } else {
            let mut parts = vec![format!("已完成 {}/{}", count_kind("done"), all_steps.len())];
            let doing = count_kind("doing");
            if doing > 0 {
                parts.push(format!("进行中 {doing}"));
            }
            let you = count_kind("you");
            if you > 0 {
                parts.push(format!("待你处理 {you}"));
            }
            parts.join(" · ")
        };

        let is_open = self.brain_jobs.is_open("section|plan");
        let leader = self.leader.clone();

        // 历史计划选择器与删除旧计划按钮
        let picker = has_history.then(|| {
            let label = match old {
                Some(h) => format!("{} 换下的计划（{} 步）", crate::brain_jobs::when(h.archived_at), h.steps.len()),
                None => format!("当前计划（{} 步）", overview.steps.len()),
            };
            let drop_one = old.map(|h| {
                self.armed_remove_button(
                    group,
                    "plans",
                    vec![h.id.to_string()],
                    "删了找不回，确认？",
                    "删除这份",
                    true,
                    cx,
                )
            });
            let drop_all = (old.is_some() && overview.history.len() > 1).then(|| {
                let ids: Vec<String> = overview.history.iter().map(|h| h.id.to_string()).collect();
                let prompt = format!("{} 份旧计划都删，找不回，确认？", ids.len());
                self.armed_remove_button(group, "plans", ids, &prompt, "删除全部旧计划", true, cx)
            });
            let dropdown_open = self.brain_jobs.plan.history_open;
            let history_items = overview.history.clone();
            let current_count = overview.steps.len();
            let current_show = self.brain_jobs.plan.show_history;

            let trig_cell = self.brain_jobs.plan.history_trig_bounds.clone();
            let menu_cell = self.brain_jobs.plan.history_menu_bounds.clone();
            let hub_hist = cx.weak_entity();

            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .relative()
                .child(
                    div()
                        .id("plan-history-select")
                        .relative()
                        .max_w(px(260.))
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgba(0xcdcde4cc))
                        .bg(rgba(0xffffffd9))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(rgb(0x44506a))
                        .cursor_pointer()
                        .tooltip(ui::hover_tip("选择要查看的计划"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.brain_jobs.plan.history_open = !this.brain_jobs.plan.history_open;
                            cx.notify();
                        }))
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    trig_cell.set(bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(div().text_color(rgba(ACCENT2)).text_size(px(10.)).child("▾")),
                )
                .when(dropdown_open, |d| {
                    let trig_for_menu = self.brain_jobs.plan.history_trig_bounds.clone();
                    let menu_for_cap = menu_cell.clone();
                    d.child(
                        deferred(
                            div()
                                .id("plan-history-menu")
                                .absolute()
                                .top(px(32.))
                                .left_0()
                                .occlude()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .min_w(px(230.))
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .p(px(5.))
                                .rounded(px(12.))
                                .border_1()
                                .border_color(rgba(0xfffffff2))
                                .bg(rgba(0xfbfbfffa))
                                .shadow(vec![BoxShadow {
                                    color: rgba(0x464a8238).into(),
                                    offset: point(px(0.), px(12.)),
                                    blur_radius: crate::ui::css_blur(28.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    canvas(
                                        move |bounds, _, _| {
                                            menu_cell.set(bounds);
                                        },
                                        move |_, _, window, _| {
                                            let mb = menu_for_cap.clone();
                                            let tb = trig_for_menu.clone();
                                            let hub_c = hub_hist.clone();
                                            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                                                if phase == DispatchPhase::Capture {
                                                    let pos = ev.position;
                                                    if !mb.get().contains(&pos) && !tb.get().contains(&pos) {
                                                        let _ = hub_c.update(cx, |this, cx| {
                                                            if this.brain_jobs.plan.history_open {
                                                                this.brain_jobs.plan.history_open = false;
                                                                cx.notify();
                                                            }
                                                        });
                                                        window.refresh();
                                                    }
                                                }
                                            });
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .child(
                                    div()
                                        .id("plan-hist-current")
                                        .px(px(10.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .when(current_show.is_none(), |d| d.bg(rgba(0xa598d838)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)))
                                        .when(current_show.is_some(), |d| d.text_color(rgb(0x4b5373)).hover(|d| d.bg(rgba(0xa598d824))))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.brain_jobs.plan.show_history = None;
                                            this.brain_jobs.plan.filter.clear();
                                            this.brain_jobs.plan.pick = None;
                                            this.brain_jobs.plan.history_open = false;
                                            cx.notify();
                                        }))
                                        .child(format!("当前计划（{current_count} 步）")),
                                )
                                .children(history_items.into_iter().map(|h| {
                                    let on = current_show == Some(h.id);
                                    let hid = h.id;
                                    div()
                                        .id(SharedString::from(format!("plan-hist-{hid}")))
                                        .px(px(10.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .when(on, |d| d.bg(rgba(0xa598d838)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)))
                                        .when(!on, |d| d.text_color(rgb(0x4b5373)).hover(|d| d.bg(rgba(0xa598d824))))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.brain_jobs.plan.show_history = Some(hid);
                                            this.brain_jobs.plan.filter.clear();
                                            this.brain_jobs.plan.pick = None;
                                            this.brain_jobs.plan.history_open = false;
                                            cx.notify();
                                        }))
                                        .child(format!("{} 换下的计划（{} 步）", crate::brain_jobs::when(h.archived_at), h.steps.len()))
                                })),
                        )
                        .with_priority(2),
                    )
                })
                .children(drop_one)
                .children(drop_all)
        });

        let body = if !is_open {
            self.hide_plan_tip();
            div().into_any_element()
        } else if all_steps.is_empty() {
            div()
                .pt(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(picker)
                .child(
                    div()
                        .py(px(22.))
                        .px(px(4.))
                        .text_size(px(13.))
                        .text_color(rgb(0x666d8c))
                        .child(format!("{}当前没有计划，可切换查看以前的计划。", crate::inquiries::ld(&leader, false, true))),
                )
                .into_any_element()
        } else {
            self.render_plan_flow(all_steps, &overview.jobs, group, picker, window, cx)
        };

        crate::brain_jobs::section_block(&self.motion, "section|plan", "计划", glance, is_open, body, cx)
    }

    fn render_plan_flow(
        &mut self,
        all: &[PlanStep],
        jobs: &[BrainJob],
        group: &str,
        picker: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter = self.brain_jobs.plan.filter.clone();
        let (vis_refs, folded_count) = visible_steps(all, &filter);
        let steps: Vec<PlanStep> = vis_refs.into_iter().cloned().collect();
        let by_id: HashMap<i64, &PlanStep> = steps.iter().map(|s| (s.id, s)).collect();

        let layout_nodes: Vec<LayoutNode> = steps
            .iter()
            .map(|s| LayoutNode { id: s.id.to_string(), w: NODE_W, h: NODE_H })
            .collect();
        let layout_edges: Vec<(String, String)> = steps
            .iter()
            .flat_map(|s| {
                s.depends
                    .iter()
                    .filter(|id| by_id.contains_key(id))
                    .map(move |id| (id.to_string(), s.id.to_string()))
            })
            .collect();
        let sig = steps_signature(&layout_nodes, &layout_edges);
        let layout = match &self.brain_jobs.plan.cached_layout {
            Some((cached_sig, cached)) if *cached_sig == sig => cached.clone(),
            _ => {
                let computed = layout_plan(&layout_nodes, &layout_edges, GAP_Y, GAP_X);
                self.brain_jobs.plan.cached_layout = Some((sig, computed.clone()));
                computed
            }
        };
        let graph_w = layout.width.max(1.0);
        let graph_h = layout.height.max(1.0);

        let auto_scale = self.auto_scale_for(graph_w, graph_h);
        let fit_scale = self.fit_scale_for(graph_w, graph_h);
        let stage_h = (graph_h * auto_scale + 24.0).clamp(150.0, 520.0);
        let b = self.brain_jobs.plan.stage_bounds.get();
        let stage_w = f32::from(b.size.width);

        if let Some(g) = self.brain_jobs.plan.glide {
            let raw_t = (g.start.elapsed().as_secs_f32() / 0.22).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - raw_t).powi(3);
            self.brain_jobs.plan.scale = g.from_scale + (g.to_scale - g.from_scale) * ease;
            self.brain_jobs.plan.pan_x = g.from_pan_x + (g.to_pan_x - g.from_pan_x) * ease;
            self.brain_jobs.plan.pan_y = g.from_pan_y + (g.to_pan_y - g.from_pan_y) * ease;
            if raw_t >= 1.0 {
                self.brain_jobs.plan.glide = None;
            } else {
                window.request_animation_frame();
            }
        } else {
            let target_scale = match self.brain_jobs.plan.mode {
                ViewMode::Auto => auto_scale,
                ViewMode::Fit => fit_scale,
                ViewMode::Manual => self.brain_jobs.plan.scale,
            };
            self.brain_jobs.plan.scale = target_scale;
            if stage_w > 1.0 && !self.brain_jobs.plan.pan_initialized {
                // 首次在视口内居中（之后拖拽或点击定位保持用户偏移）
                self.brain_jobs.plan.pan_x = ((stage_w - graph_w * target_scale) / 2.0).max(12.0);
                self.brain_jobs.plan.pan_y = ((stage_h - graph_h * target_scale) / 2.0).max(12.0);
                self.brain_jobs.plan.pan_initialized = true;
            }
        }
        let scale = self.brain_jobs.plan.scale;
        let pan_x = self.brain_jobs.plan.pan_x;
        let pan_y = self.brain_jobs.plan.pan_y;

        // 筛选栏
        let kinds = ["doing", "review", "you", "waiting", "todo", "done"];
        let mut filter_pills: Vec<AnyElement> = Vec::new();
        {
            let on = filter == "all";
            let all_dot = canvas(
                |_, _, _| {},
                |bounds, _, window, _| {
                    let cx_p = f32::from(bounds.origin.x + bounds.size.width * 0.5);
                    let cy_p = f32::from(bounds.origin.y + bounds.size.height * 0.5);
                    let r = f32::from(bounds.size.width.min(bounds.size.height)) * 0.5;
                    let quadrants = [
                        (-std::f32::consts::FRAC_PI_2, 0.0f32, 0x4a9f7bffu32),
                        (0.0, std::f32::consts::FRAC_PI_2, 0xb5873aff),
                        (std::f32::consts::FRAC_PI_2, std::f32::consts::PI, 0x6c86b6ff),
                        (std::f32::consts::PI, std::f32::consts::PI * 1.5, 0x7f74b4ff),
                    ];
                    for (a0, a1, col) in quadrants {
                        let mut pb = PathBuilder::fill();
                        pb.move_to(point(px(cx_p), px(cy_p)));
                        for i in 0..=4 {
                            let a = a0 + (a1 - a0) * (i as f32 / 4.0);
                            pb.line_to(point(px(cx_p + r * a.cos()), px(cy_p + r * a.sin())));
                        }
                        pb.close();
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, rgba(col));
                        }
                    }
                },
            )
            .size(px(6.));
            filter_pills.push(
                div()
                    .id("plan-filter-all")
                    .px(px(11.))
                    .py(px(3.))
                    .rounded_full()
                    .border_1()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .when(on, |d| d.bg(white()).border_color(rgba(0x3940578c)).text_color(rgba(INK)))
                    .when(!on, |d| {
                        d.bg(rgba(0x3940571a))
                            .border_color(transparent_black())
                            .text_color(rgba(INK))
                            .hover(|d| d.bg(rgba(0x39405729)))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.brain_jobs.plan.filter = if this.brain_jobs.plan.filter == "all" { String::new() } else { "all".into() };
                        cx.notify();
                    }))
                    .child(all_dot)
                    .child(format!("全部 {}", all.len()))
                    .into_any_element(),
            );
        }
        for kind in kinds {
            let count = all.iter().filter(|s| step_kind(s) == kind).count();
            if count == 0 {
                continue;
            }
            let (_, word, tone) = step_look(kind);
            let on = filter == kind;
            let k_str = kind.to_string();
            filter_pills.push(
                div()
                    .id(SharedString::from(format!("plan-filter-{kind}")))
                    .px(px(11.))
                    .py(px(3.))
                    .rounded_full()
                    .border_1()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.5))
                    .text_color(rgba(tone))
                    .cursor_pointer()
                    .when(on, |d| d.bg(white()).border_color(rgba((tone & 0xffffff00) | 0x8c)))
                    .when(!on, |d| {
                        d.bg(tint_tone(tone, 0.11, 0.5))
                            .border_color(transparent_black())
                            .hover(|d| d.bg(tint_tone(tone, 0.18, 0.7)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.brain_jobs.plan.filter = if this.brain_jobs.plan.filter == k_str { String::new() } else { k_str.clone() };
                        cx.notify();
                    }))
                    .child(div().size(px(6.)).rounded_full().bg(rgba(tone)))
                    .child(format!("{word} {count}"))
                    .into_any_element(),
            );
        }

        // 缩放工具栏
        let zoom_out_disabled = scale <= ZOOM_MIN + 1e-3;
        let zoom_in_disabled = scale >= ZOOM_MAX - 1e-3;
        let zoom_toolbar = div()
            .ml_auto()
            .p(px(2.))
            .rounded_full()
            .border_1()
            .border_color(rgba(0xfffffff2))
            .bg(rgba(0xffffff99))
            .flex()
            .items_center()
            .gap(px(1.))
            .child(
                div()
                    .id("plan-zoom-out")
                    .min_w(px(24.))
                    .h(px(24.))
                    .px(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.))
                    .text_color(rgb(0x666d8c))
                    .tooltip(ui::hover_tip("缩小"))
                    .when(zoom_out_disabled, |d| d.opacity(0.35))
                    .when(!zoom_out_disabled, |d| {
                        d.cursor_pointer().hover(|d| d.bg(rgba(0xa598d829)).text_color(rgba(ACCENT2))).on_click(cx.listener(move |this, _, _, cx| {
                            let target = ZOOM_STEPS.iter().rev().copied().find(|&s| s < this.brain_jobs.plan.scale - 0.01).unwrap_or(ZOOM_MIN);
                            this.zoom_center(target, ViewMode::Manual, graph_w, graph_h, cx);
                        }))
                    })
                    .child("−"),
            )
            .child(
                div()
                    .id("plan-zoom-reset")
                    .min_w(px(44.))
                    .h(px(24.))
                    .px(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(rgb(0x666d8c))
                    .cursor_pointer()
                    .tooltip(ui::hover_tip("回到 100%"))
                    .hover(|d| d.bg(rgba(0xa598d829)).text_color(rgba(ACCENT2)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.zoom_center(1.0, ViewMode::Manual, graph_w, graph_h, cx);
                    }))
                    .child(format!("{}%", (scale * 100.0).round() as i32)),
            )
            .child(
                div()
                    .id("plan-zoom-in")
                    .min_w(px(24.))
                    .h(px(24.))
                    .px(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.))
                    .text_color(rgb(0x666d8c))
                    .tooltip(ui::hover_tip("放大"))
                    .when(zoom_in_disabled, |d| d.opacity(0.35))
                    .when(!zoom_in_disabled, |d| {
                        d.cursor_pointer().hover(|d| d.bg(rgba(0xa598d829)).text_color(rgba(ACCENT2))).on_click(cx.listener(move |this, _, _, cx| {
                            let target = ZOOM_STEPS.iter().copied().find(|&s| s > this.brain_jobs.plan.scale + 0.01).unwrap_or(ZOOM_MAX);
                            this.zoom_center(target, ViewMode::Manual, graph_w, graph_h, cx);
                        }))
                    })
                    .child("+"),
            )
            .child(
                div()
                    .id("plan-zoom-fit")
                    .min_w(px(24.))
                    .h(px(24.))
                    .px(px(6.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(rgb(0x666d8c))
                    .cursor_pointer()
                    .tooltip(ui::hover_tip("一屏看完"))
                    .hover(|d| d.bg(rgba(0xa598d829)).text_color(rgba(ACCENT2)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.zoom_center(fit_scale, ViewMode::Fit, graph_w, graph_h, cx);
                    }))
                    .child("⛶"),
            );

        let filters_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(picker)
            .children(filter_pills)
            .when(folded_count > 0, |d| {
                d.child(
                    div()
                        .id("plan-folded-hint")
                        .px(px(4.))
                        .py(px(2.))
                        .text_size(px(11.5))
                        .text_color(rgb(0x7f86a3))
                        .cursor_pointer()
                        .hover(|d| d.text_color(rgba(ACCENT2)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.brain_jobs.plan.filter = "all".into();
                            cx.notify();
                        }))
                        .child(format!("已折叠 {folded_count} 个不影响后续的已完成步骤 ▸")),
                )
            })
            .child(zoom_toolbar);

        // 链路高亮集合
        let hovered_id = self.brain_jobs.plan.hovered;
        let traced = hovered_id.map(|hid| trace_chain(&layout.edges, &hid.to_string()));
        let is_dim = |step: &PlanStep| !filter.is_empty() && filter != "all" && step_kind(step) != filter;

        // 绘制背景点阵 + 正交边 + 箭头
        let stage_bounds_cell = self.brain_jobs.plan.stage_bounds.clone();
        let hub_weak = cx.weak_entity();
        let hub_paint = cx.weak_entity();
        let auto_or_fit = self.brain_jobs.plan.mode != ViewMode::Manual;
        let edges_for_paint = layout.edges.clone();
        let edge_meta: HashMap<String, (bool, bool, bool)> = steps
            .iter()
            .map(|s| (s.id.to_string(), (s.status == "done", step_kind(s) == "doing", is_dim(s))))
            .collect();
        let traced_edges = traced.as_ref().map(|(_, p)| p.clone());
        let flow_offset = self.motion.dash_offset(FLOW_SPEED_PX_S, FLOW_CYCLE_PX);
        let drag_active = self.brain_jobs.plan.drag.is_some();
        let has_doing = steps.iter().any(|s| step_kind(s) == "doing");
        let has_you = steps.iter().any(|s| step_kind(s) == "you");
        let has_flow = has_doing || traced_edges.as_ref().is_some_and(|p| !p.is_empty());
        let you_pulse = if has_you { self.motion.pulse_01(PULSE_CALL_MS) } else { 0.0 };
        let spin_t = self.brain_jobs.plan.spin_start.elapsed().as_secs_f32().rem_euclid(3.6) / 3.6;
        let hover_lift_state = self.brain_jobs.plan.hover_lift;
        let lift_animating = hover_lift_state.is_some_and(|(_, st)| st.elapsed().as_secs_f32() < 0.14);
        if lift_animating {
            window.request_animation_frame();
        } else if has_doing || has_you || has_flow {
            self.pulse_frame(cx);
        }

        let tip_active = self.brain_jobs.plan.tip_node.is_some();
        let bg_and_edges = canvas(
            move |bounds, window, _| {
                let prev = stage_bounds_cell.get();
                stage_bounds_cell.set(bounds);
                let width_changed =
                    auto_or_fit && (f32::from(prev.size.width) - f32::from(bounds.size.width)).abs() > 1.0;
                let origin_moved = tip_active
                    && ((f32::from(prev.origin.x) - f32::from(bounds.origin.x)).abs() > 0.5
                        || (f32::from(prev.origin.y) - f32::from(bounds.origin.y)).abs() > 0.5);
                if width_changed || origin_moved {
                    let hub = hub_weak.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = hub.update(cx, |this, cx| {
                            if origin_moved {
                                this.hide_plan_tip();
                            }
                            cx.notify();
                        });
                    });
                }
            },
            move |bounds, _, window, _| {
                let ox = f32::from(bounds.origin.x) + pan_x;
                let oy = f32::from(bounds.origin.y) + pan_y;
                let bw = f32::from(bounds.size.width);
                let bh = f32::from(bounds.size.height);

                // 拖出画布不中断：窗口级捕获移动和松手，且不改变缩放模式
                if drag_active {
                    let hub_m = hub_paint.clone();
                    let hub_u = hub_paint.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = hub_m.update(cx, |this, cx| {
                                let Some(mut drag) = this.brain_jobs.plan.drag else { return };
                                let dx = f32::from(ev.position.x) - drag.start_x;
                                let dy = f32::from(ev.position.y) - drag.start_y;
                                if !drag.moved && dx.hypot(dy) < 4.0 {
                                    return;
                                }
                                drag.moved = true;
                                this.hide_plan_tip();
                                this.brain_jobs.plan.drag = Some(drag);
                                this.brain_jobs.plan.glide = None;
                                this.brain_jobs.plan.pan_initialized = true;
                                this.brain_jobs.plan.pan_x = drag.start_pan_x + dx;
                                this.brain_jobs.plan.pan_y = drag.start_pan_y + dy;
                                cx.notify();
                            });
                            window.refresh();
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = hub_u.update(cx, |this, cx| {
                                if let Some(drag) = this.brain_jobs.plan.drag.take() {
                                    if drag.moved {
                                        this.brain_jobs.plan.suppress_click = true;
                                    }
                                    cx.notify();
                                }
                            });
                            window.refresh();
                        }
                    });
                }

                // 点阵底纹（18px * scale 间距）
                if bw.is_finite() && bh.is_finite() && pan_x.is_finite() && pan_y.is_finite() {
                    let step_grid = (18.0 * scale).max(7.0);
                    let start_gx = (pan_x.rem_euclid(step_grid)) + f32::from(bounds.origin.x);
                    let start_gy = (pan_y.rem_euclid(step_grid)) + f32::from(bounds.origin.y);
                    let dot_color = rgba(0x7f74b438);
                    let mut gy = start_gy;
                    while gy < f32::from(bounds.origin.y) + bh {
                        let mut gx = start_gx;
                        while gx < f32::from(bounds.origin.x) + bw {
                            window.paint_quad(fill(
                                Bounds::new(point(px(gx), px(gy)), size(px(2.0), px(2.0))),
                                dot_color,
                            ));
                            gx += step_grid;
                        }
                        gy += step_grid;
                    }
                }

                // 边与箭头
                for edge in &edges_for_paint {
                    let (from_done, _, from_dim) = edge_meta.get(&edge.from).copied().unwrap_or((false, false, false));
                    let (_, to_doing, to_dim) = edge_meta.get(&edge.to).copied().unwrap_or((false, false, false));
                    let lit = traced_edges.as_ref().map(|p| p.contains(&(edge.from.clone(), edge.to.clone())));

                    let mut color: Hsla = if lit == Some(true) {
                        rgba(ACCENT2).into()
                    } else if to_doing {
                        rgb(0x4a9f7b).into()
                    } else if from_done {
                        rgb(0xc4bce5).into()
                    } else {
                        rgb(0xc9cbe0).into()
                    };
                    if lit == Some(false) {
                        color.a *= 0.14;
                    } else if from_dim && to_dim {
                        color.a *= 0.25;
                    }

                    let stroke_w = if lit == Some(true) { 2.2 * scale } else { 1.6 * scale }.max(1.0);
                    if to_doing || lit == Some(true) {
                        paint_flowing_edge(
                            window,
                            edge,
                            ox,
                            oy,
                            scale,
                            stroke_w,
                            color,
                            (5.0 * scale).max(3.0),
                            (7.0 * scale).max(3.0),
                            flow_offset * scale.max(0.5),
                        );
                    } else {
                        let mut pb = PathBuilder::stroke(px(stroke_w));
                        for seg in &edge.segments {
                            match *seg {
                                PathSeg::MoveTo(x, y) => pb.move_to(point(px(ox + x * scale), px(oy + y * scale))),
                                PathSeg::LineTo(x, y) => pb.line_to(point(px(ox + x * scale), px(oy + y * scale))),
                                PathSeg::QuadTo(cx, cy, x, y) => pb.curve_to(
                                    point(px(ox + x * scale), px(oy + y * scale)),
                                    point(px(ox + cx * scale), px(oy + cy * scale)),
                                ),
                            }
                        }
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, color);
                        }
                    }

                    // 箭头继承边颜色（沿水平入端向右）
                    let ax = ox + edge.end_x * scale;
                    let ay = oy + edge.end_y * scale;
                    let aw = 5.2 * scale;
                    let ah = 3.2 * scale;
                    let mut arrow = PathBuilder::stroke((1.4 * scale).max(1.0).into());
                    arrow.move_to(point(px(ax - aw), px(ay - ah)));
                    arrow.line_to(point(px(ax), px(ay)));
                    arrow.line_to(point(px(ax - aw), px(ay + ah)));
                    if let Ok(path) = arrow.build() {
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .size_full();

        // 节点卡片
        let far = scale < 0.85;
        let tiny = scale < 0.6;
        let pick = self.brain_jobs.plan.pick;
        let raw_hovered_id = self.brain_jobs.plan.raw_hovered;
        let leader = self.leader.clone();
        let layout_for_click = layout.clone();
        let mut tip_metrics: HashMap<i64, (String, String, usize, bool)> = HashMap::new();
        let node_elements: Vec<AnyElement> = steps
            .iter()
            .filter_map(|step| {
                let pos = layout.at.get(&step.id.to_string())?;
                let kind = step_kind(step);
                let (icon_glyph, _, tone) = step_look(kind);
                let dim = is_dim(step);
                let lit = traced.as_ref().map(|(nodes, _)| nodes.contains(&step.id.to_string()));
                let picked = pick == Some(step.id);

                let job = step.job.as_deref().and_then(|jid| jobs.iter().find(|j| j.id == jid));
                let who = step.name.as_deref().or(step.owner.as_deref()).unwrap_or("");
                let note_non_empty = step_note_non_empty(step);
                let line = match kind {
                    "doing" => match job {
                        Some(j) => format!("{who} · {}", crate::brain_jobs::span(j.created_at, chrono::Local::now().timestamp_millis())),
                        None => who.to_string(),
                    },
                    "review" => format!("{who} 已提交，{}审核中", crate::inquiries::ld(&leader, false, true)),
                    "you" => {
                        if step.wait_key.is_some() {
                            match note_non_empty {
                                Some(n) => format!("待你在协作问答中回答：{n}"),
                                None => "待你在协作问答中回答".into(),
                            }
                        } else {
                            format!("待你处理：{}", note_non_empty.unwrap_or("—"))
                        }
                    }
                    "waiting" => format!("等待：{}", note_non_empty.unwrap_or("—")),
                    _ => note_non_empty.unwrap_or(who).to_string(),
                };
                let held = if step.status == "done" { 0 } else { blocked_count(&steps, step.id) };

                let node_bg = if kind == "done" {
                    rgba(0xffffff80).into()
                } else {
                    tint_tone(tone, 0.11, 0.90)
                };
                let radius = (12.0 * scale).max(6.0);
                let title_size = (if far { (12.5f32 * 0.85).min(26.0 * scale) } else { 12.5 * scale }).max(10.0);
                let foot_size = (11.5 * scale).max(9.0);
                let pad_x = (12.0 * scale).max(5.0);
                let pad_y = (9.0 * scale).max(4.0);
                let icon_reserve = if tiny { 0.0 } else { (17.0 * scale).max(11.0) + (6.0 * scale).max(3.0) };
                let avail_w = (NODE_W * scale - pad_x * 2.0 - icon_reserve).max(20.0);
                let line_units = avail_w / title_size;
                let max_title_lines = if tiny { 2 } else if far { 3 } else { 2 };
                let (clamped_title, title_truncated) = clamp_title_lines(&step.title, max_title_lines, line_units);
                let foot_avail_units = (NODE_W * scale - pad_x * 2.0).max(20.0) / foot_size;
                let show_tip = should_show_plan_tip(scale, title_truncated, &line, foot_avail_units, held);
                tip_metrics.insert(step.id, (step.title.clone(), line.clone(), held, show_tip));

                let step_id = step.id;
                let mut opacity = 1.0f32;
                if lit == Some(false) {
                    opacity = 0.32;
                } else if dim {
                    opacity = 0.30;
                }
                let hover_lift_y = if raw_hovered_id == Some(step_id) {
                    let t = hover_lift_state
                        .filter(|(id, _)| *id == step_id)
                        .map_or(1.0, |(_, st)| (st.elapsed().as_secs_f32() / 0.14).clamp(0.0, 1.0));
                    let ease = 1.0 - (1.0 - t).powi(2);
                    -2.0 * ease
                } else {
                    0.0
                };
                let is_lifted = raw_hovered_id == Some(step_id);
                let click_layout = layout_for_click.clone();

                Some(
                    div()
                        .id(SharedString::from(format!("plan-node-{step_id}")))
                        .absolute()
                        .left(px(pan_x + pos.x * scale))
                        .top(px(pan_y + pos.y * scale + hover_lift_y))
                        .w(px(NODE_W * scale))
                        .h(px(NODE_H * scale))
                        .px(px(pad_x))
                        .py(px(pad_y))
                        .rounded(px(radius))
                        .bg(node_bg)
                        .border_1()
                        .border_color(if picked {
                            rgb(0xa598d8)
                        } else if kind == "doing" {
                            rgba(0x4a9f7b59)
                        } else if kind == "you" {
                            rgba(0xb5873a99)
                        } else {
                            rgba(0xfffffff2)
                        })
                        .when(picked, |d| d.shadow(vec![crate::ui::ring(rgb(0xa598d8).into(), 2.0)]))
                        .when(!picked && kind == "you", |d| {
                            let halo_alpha = (34.0 + 44.0 * you_pulse).round() as u32;
                            let halo_spread = 1.5 + 3.5 * you_pulse;
                            d.shadow(vec![crate::ui::ring(rgba((0xb5873a << 8) | halo_alpha).into(), halo_spread)])
                        })
                        .when(!picked && kind != "done" && kind != "you", |d| {
                            d.shadow(vec![BoxShadow {
                                color: if is_lifted { rgba(0x5a60962b).into() } else { rgba(0x6064a017).into() },
                                offset: point(px(0.), px(if is_lifted { 6. } else { 4. })),
                                blur_radius: crate::ui::css_blur(if is_lifted { 18. } else { 14. }),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                        })
                        .opacity(opacity)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .when(far, |d| d.justify_center())
                        .when(!far, |d| d.justify_between())
                        .cursor_pointer()
                        .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                            if *hovering {
                                if this.brain_jobs.plan.raw_hovered != Some(step_id) {
                                    this.brain_jobs.plan.raw_hovered = Some(step_id);
                                    this.brain_jobs.plan.hover_lift = Some((step_id, Instant::now()));
                                    this.schedule_plan_trace(Some(step_id), trace_delay_ms(true, true), cx);
                                    this.schedule_plan_tip(Some(step_id), cx);
                                    cx.notify();
                                }
                            } else if this.brain_jobs.plan.raw_hovered == Some(step_id) {
                                this.brain_jobs.plan.raw_hovered = None;
                                this.brain_jobs.plan.hover_lift = None;
                                this.schedule_plan_tip(None, cx);
                                let delay = trace_delay_ms(false, this.brain_jobs.plan.stage_hovered);
                                this.schedule_plan_trace(None, delay, cx);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.brain_jobs.plan.suppress_click {
                                return;
                            }
                            this.hide_plan_tip();
                            let next = if this.brain_jobs.plan.pick == Some(step_id) { None } else { Some(step_id) };
                            this.brain_jobs.plan.pick = next;
                            if next.is_some() {
                                this.motion.open_fold("plan-detail");
                                this.reveal_plan_node(step_id, &click_layout);
                            }
                            cx.notify();
                        }))
                        .when(kind == "doing", |d| d.child(paint_doing_spin_ring(radius, spin_t)))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px((6.0 * scale).max(3.0)))
                                .when(!tiny, |d| {
                                    d.child(
                                        div()
                                            .mt(px(1.))
                                            .size(px((17.0 * scale).max(11.0)))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(tint_tone(tone, 0.17, 1.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px((9.0 * scale).max(7.0)))
                                            .text_color(rgba(tone))
                                            .child(icon_glyph),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(title_size))
                                        .line_height(px((title_size * 1.4).max(13.0)))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if kind == "done" { rgb(0x666d8c) } else { rgba(INK) })
                                        .child(clamped_title),
                                ),
                        )
                        .when(!far, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(foot_size))
                                            .text_color(rgb(0x666d8c))
                                            .child(line),
                                    )
                                    .when(held > 0, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .px(px((7.0 * scale).max(4.0)))
                                                .rounded_full()
                                                .bg(rgba(0xb0634f1a))
                                                .text_size(px((10.5 * scale).max(8.5)))
                                                .text_color(rgb(0xb0634f))
                                                .child(format!("阻塞 {held} 项")),
                                        )
                                    }),
                            )
                        })
                        .into_any_element(),
                )
            })
            .collect();

        // 悬停气泡（窗口级浮层，脱离 plan-stage 的 overflow_hidden 裁切；定位规则照 Tauri project_brain_jobs.ts:347-349）
        let vp = window.viewport_size();
        let win_w = f32::from(vp.width).max(320.0);
        let tip_measured_cell = self.brain_jobs.plan.tip_measured.clone();
        let hub_tip = cx.weak_entity();
        let hover_tip: Option<AnyElement> = self.brain_jobs.plan.tip_node.and_then(|hid| {
            if stage_w <= 1.0 {
                return None;
            }
            let pos = layout.at.get(&hid.to_string())?;
            let (title, line, held, show) = tip_metrics.get(&hid)?;
            if !*show {
                return None;
            }
            let lift_y = if raw_hovered_id == Some(hid) { -2.0 } else { 0.0 };
            let node_left = f32::from(b.origin.x) + pan_x + pos.x * scale;
            let node_top = f32::from(b.origin.y) + pan_y + pos.y * scale + lift_y;
            let node_w = NODE_W * scale;
            let node_h = NODE_H * scale;
            let head = format!("#{hid} {title}");
            let foot = if *held > 0 {
                format!("{line} · 阻塞 {held} 项")
            } else {
                line.clone()
            };
            let max_tip_w = 280.0f32.min((win_w - 16.0).max(120.0));
            let (tip_w, tip_h) = match tip_measured_cell.get() {
                Some((mid, mw, mh)) if mid == hid && mw > 1.0 && mh > 1.0 => (mw, mh),
                _ => estimate_plan_tip_size(&head, &foot, max_tip_w),
            };
            let (tip_left, tip_top, placed_above) =
                plan_tip_placement(node_left, node_top, node_w, node_h, tip_w, tip_h, win_w);
            let measure_cell = tip_measured_cell.clone();
            let hub_c = hub_tip.clone();
            let bubble = div()
                .relative()
                .max_w(px(max_tip_w))
                .px(px(11.))
                .py(px(8.))
                .rounded(px(11.))
                .border_1()
                .border_color(rgba(0xfffffff2))
                .bg(rgba(0xffffffeb))
                .shadow(vec![BoxShadow {
                    color: rgba(0x5a609629).into(),
                    offset: point(px(0.), px(10.)),
                    blur_radius: crate::ui::css_blur(28.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    canvas(
                        move |bounds, window, _| {
                            let mw = f32::from(bounds.size.width);
                            let mh = f32::from(bounds.size.height);
                            if mw <= 1.0 || mh <= 1.0 {
                                return;
                            }
                            let prev = measure_cell.get();
                            let changed = prev.map_or(true, |(pid, pw, ph)| {
                                pid != hid || (pw - mw).abs() > 0.5 || (ph - mh).abs() > 0.5
                            });
                            if changed {
                                measure_cell.set(Some((hid, mw, mh)));
                                let hub = hub_c.clone();
                                window.on_next_frame(move |_, cx| {
                                    let _ = hub.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.75))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(INK))
                        .child(head),
                )
                .when(!foot.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(19.2))
                            .text_color(rgb(0x666d8c))
                            .child(foot),
                    )
                });
            let tip_el = self.motion.apply_fold_in("plan-tip", bubble);
            let (anchor, pos_pt) = if placed_above {
                (Anchor::BottomLeft, point(px(tip_left), px(node_top - 8.0)))
            } else {
                (Anchor::TopLeft, point(px(tip_left), px(tip_top)))
            };
            Some(
                deferred(anchored().anchor(anchor).position(pos_pt).snap_to_window().child(tip_el))
                    .with_priority(6)
                    .into_any_element(),
            )
        });

        let fade_l = pan_x < -2.0;
        let fade_r = stage_w > 1.0 && pan_x + graph_w * scale > stage_w + 2.0;
        let fade_t = pan_y < -2.0;
        let fade_b = pan_y + graph_h * scale > stage_h + 2.0;

        let panning = self.brain_jobs.plan.drag.as_ref().is_some_and(|d| d.moved);
        let stage = div()
            .id("plan-stage")
            .w_full()
            .h(px(stage_h))
            .relative()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(rgba(0xffffffd9))
            .bg(rgba(0xf7f6fd8c))
            .when(panning, |d| d.cursor_grabbing())
            .when(!panning, |d| d.cursor_grab())
            .on_hover(cx.listener(|this, hovering: &bool, _, cx| {
                this.brain_jobs.plan.stage_hovered = *hovering;
                if !*hovering {
                    this.brain_jobs.plan.raw_hovered = None;
                    this.brain_jobs.plan.hover_lift = None;
                    this.schedule_plan_tip(None, cx);
                    if this.brain_jobs.plan.hovered.is_some() {
                        this.schedule_plan_trace(None, trace_delay_ms(false, false), cx);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.brain_jobs.plan.suppress_click = false;
                if this.hide_plan_tip() {
                    cx.notify();
                }
                if ev.click_count == 2 && this.brain_jobs.plan.raw_hovered.is_none() {
                    this.zoom_center(fit_scale, ViewMode::Fit, graph_w, graph_h, cx);
                    return;
                }
                this.brain_jobs.plan.drag = Some(DragState {
                    start_x: f32::from(ev.position.x),
                    start_y: f32::from(ev.position.y),
                    start_pan_x: this.brain_jobs.plan.pan_x,
                    start_pan_y: this.brain_jobs.plan.pan_y,
                    moved: false,
                });
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(mut drag) = this.brain_jobs.plan.drag else { return };
                let dx = f32::from(ev.position.x) - drag.start_x;
                let dy = f32::from(ev.position.y) - drag.start_y;
                if !drag.moved && dx.hypot(dy) < 4.0 {
                    return;
                }
                drag.moved = true;
                this.hide_plan_tip();
                this.brain_jobs.plan.drag = Some(drag);
                this.brain_jobs.plan.glide = None;
                this.brain_jobs.plan.pan_initialized = true;
                this.brain_jobs.plan.pan_x = drag.start_pan_x + dx;
                this.brain_jobs.plan.pan_y = drag.start_pan_y + dy;
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(drag) = this.brain_jobs.plan.drag.take() {
                    if drag.moved {
                        this.brain_jobs.plan.suppress_click = true;
                    }
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let dy = match ev.delta {
                    ScrollDelta::Lines(p) => p.y * 28.0,
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                };
                if dy.abs() < 0.01 {
                    return;
                }
                this.brain_jobs.plan.mode = ViewMode::Manual;
                let factor = (dy * 0.002).exp();
                let next = this.brain_jobs.plan.scale * factor;
                this.zoom_at(next, f32::from(ev.position.x), f32::from(ev.position.y), false, cx);
            }))
            .child(bg_and_edges)
            .children(node_elements)
            .when(fade_l, |d| {
                d.child(div().absolute().top_0().bottom_0().left_0().w(px(28.)).bg(linear_gradient(90., linear_color_stop(rgba(0xf7f6fde0), 0.), linear_color_stop(rgba(0xf7f6fd00), 1.))))
            })
            .when(fade_r, |d| {
                d.child(div().absolute().top_0().bottom_0().right_0().w(px(28.)).bg(linear_gradient(270., linear_color_stop(rgba(0xf7f6fde0), 0.), linear_color_stop(rgba(0xf7f6fd00), 1.))))
            })
            .when(fade_t, |d| {
                d.child(div().absolute().top_0().left_0().right_0().h(px(24.)).bg(linear_gradient(180., linear_color_stop(rgba(0xf7f6fde0), 0.), linear_color_stop(rgba(0xf7f6fd00), 1.))))
            })
            .when(fade_b, |d| {
                d.child(div().absolute().bottom_0().left_0().right_0().h(px(24.)).bg(linear_gradient(0., linear_color_stop(rgba(0xf7f6fde0), 0.), linear_color_stop(rgba(0xf7f6fd00), 1.))))
            });

        let picked_detail = pick
            .and_then(|pid| all.iter().find(|s| s.id == pid))
            .map(|step| {
                let detail = self.render_step_detail(step, all, jobs, group, &layout, cx);
                self.motion.apply_fold_in("plan-detail", div().child(detail))
            });

        div()
            .pt(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(filters_bar)
            .child(stage)
            .children(picked_detail)
            .children(hover_tip)
            .into_any_element()
    }

    fn render_step_detail(
        &mut self,
        step: &PlanStep,
        all: &[PlanStep],
        jobs: &[BrainJob],
        group: &str,
        layout: &PlanLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = step_kind(step);
        let (icon_glyph, word, tone) = step_look(kind);
        let job = step.job.as_deref().and_then(|jid| jobs.iter().find(|j| j.id == jid));
        let held = if step.status == "done" { 0 } else { blocked_count(all, step.id) };
        let step_id = step.id;

        let owner_val = step.name.as_deref().or(step.owner.as_deref()).map(str::to_string);
        let dep_items: Vec<(i64, String)> = step
            .depends
            .iter()
            .map(|&id| {
                let title = all.iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_default();
                (id, title)
            })
            .collect();
        let usage_text = job.and_then(|j| j.usage.as_ref()).map(|u| crate::brain_jobs::job_bill(u, &self.leader));

        let detail_row = |label: &'static str, content: AnyElement| -> AnyElement {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .text_size(px(12.))
                .line_height(px(20.4))
                .child(div().w(px(52.)).flex_none().font_weight(FontWeight::MEDIUM).text_color(rgb(0x666d8c)).child(label))
                .child(div().flex_1().min_w_0().text_color(rgb(0x4b5373)).child(content))
                .into_any_element()
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(who) = owner_val {
            rows.push(detail_row("负责人", div().child(who).into_any_element()));
        }
        if !dep_items.is_empty() {
            rows.push(detail_row(
                "前置步骤",
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(dep_items.into_iter().map(|(did, dtitle)| {
                        let dep_layout = layout.clone();
                        div()
                            .id(SharedString::from(format!("plan-ref-{did}")))
                            .px(px(9.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgba(0xa598d824))
                            .text_size(px(12.))
                            .text_color(rgba(ACCENT2))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgba(0xa598d842)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hide_plan_tip();
                                this.brain_jobs.plan.pick = Some(did);
                                this.motion.open_fold("plan-detail");
                                this.reveal_plan_node(did, &dep_layout);
                                cx.notify();
                            }))
                            .child(format!("#{did} {dtitle}"))
                    }))
                    .into_any_element(),
            ));
        }
        if let Some(ut) = usage_text {
            rows.push(detail_row("用量", div().child(ut).into_any_element()));
        }
        if held > 0 {
            rows.push(detail_row("阻塞", div().child(format!("{held} 个未完成的后续步骤依赖此步骤")).into_any_element()));
        }

        let actions = job.map(|j| {
            let jid = j.id.clone();
            let seat = j.seat.clone();
            let seat_name = j.name.clone();
            let group_owned = group.to_string();
            let hidden = j.hidden;
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .pt(px(2.))
                .when(!hidden, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("plan-show-job-{jid}")))
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .text_size(px(12.))
                            .text_color(rgb(0x4b5373))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgba(0xffffff8c)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.jump_to_job(&jid, cx);
                            }))
                            .child("查看任务"),
                    )
                })
                .child(
                    text_button(SharedString::from(format!("plan-open-seat-{seat}")), format!("打开 {seat_name} 的会话"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_module(group_owned.clone(), seat.clone(), window, cx);
                        })),
                )
        });

        div()
            .rounded(px(12.))
            .border_1()
            .border_color(rgba(0xfffffff2))
            .bg(rgba(0xffffffcc))
            .px(px(16.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(tint_tone(tone, 0.14, 1.0))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(12.))
                            .text_color(rgba(tone))
                            .child(icon_glyph)
                            .child(word),
                    )
                    .child(div().flex_1().min_w_0().child(
                        crate::text::Paragraph::new(
                            vec![crate::text::Span { text: format!("#{} {}", step.id, step.title), kind: crate::text::Kind::Plain }],
                            13.5,
                            21.,
                            rgba(INK).into(),
                        )
                        .weight(FontWeight::SEMIBOLD),
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!("plan-detail-close-{step_id}")))
                            .size(px(28.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(16.))
                            .text_color(rgb(0x666d8c))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgba(0xffffff8c)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.brain_jobs.plan.pick = None;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .when_some(step.note.clone().filter(|n| !n.is_empty()), |d, note| {
                d.child(crate::text::Paragraph::new(
                    vec![crate::text::Span { text: note, kind: crate::text::Kind::Plain }],
                    12.5,
                    22.5,
                    rgb(0x4b5373).into(),
                ))
            })
            .when(!rows.is_empty(), |d| d.child(div().flex().flex_col().gap(px(6.)).children(rows)))
            .children(actions)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_title_lines, flowing_edge_dashes, layout_plan, plan_tip_placement,
        reveal_pan_for_node, should_show_plan_tip, step_note_non_empty, steps_signature,
        trace_delay_ms, visible_steps, LayoutNode, GAP_X, GAP_Y, NODE_H, NODE_W, PORT_GAP,
    };
    use crate::types::PlanStep;

    fn node(id: &str) -> LayoutNode {
        LayoutNode { id: id.into(), w: NODE_W, h: NODE_H }
    }

    #[test]
    fn empty_graph_has_zero_size() {
        let layout = layout_plan(&[], &[], GAP_Y, GAP_X);
        assert_eq!(layout.width, 0.0);
        assert!(layout.at.is_empty());
        assert!(layout.edges.is_empty());
    }

    #[test]
    fn linear_chain_places_columns_left_to_right_without_overlap() {
        let nodes = vec![node("1"), node("2"), node("3")];
        let edges = vec![("1".into(), "2".into()), ("2".into(), "3".into())];
        let layout = layout_plan(&nodes, &edges, GAP_Y, GAP_X);
        let p1 = layout.at["1"];
        let p2 = layout.at["2"];
        let p3 = layout.at["3"];
        assert!(p1.x + NODE_W < p2.x);
        assert!(p2.x + NODE_W < p3.x);
        assert!((p1.y - p2.y).abs() < 1.0);
        assert!((p2.y - p3.y).abs() < 1.0);
        assert_eq!(layout.edges.len(), 2);
    }

    #[test]
    fn diamond_graph_uses_shared_bus_and_separated_ports() {
        let nodes = vec![node("1"), node("2"), node("3"), node("4")];
        let edges = vec![
            ("1".into(), "2".into()),
            ("1".into(), "3".into()),
            ("2".into(), "4".into()),
            ("3".into(), "4".into()),
        ];
        let layout = layout_plan(&nodes, &edges, GAP_Y, GAP_X);
        let p1 = layout.at["1"];
        let p2 = layout.at["2"];
        let p3 = layout.at["3"];
        let p4 = layout.at["4"];
        // 列 0 -> 列 1 -> 列 2
        assert!(p1.x < p2.x && p2.x < p4.x);
        assert!((p2.x - p3.x).abs() < 0.1);
        // 同列节点不重叠
        assert!((p2.y - p3.y).abs() >= NODE_H + GAP_Y - 0.1);
        // 进节点 4 的两个口分开至少 PORT_GAP
        let ports: Vec<f32> = layout.edges.iter().filter(|e| e.to == "4").map(|e| e.end_y).collect();
        assert_eq!(ports.len(), 2);
        assert!((ports[0] - ports[1]).abs() >= PORT_GAP - 0.1);
    }

    #[test]
    fn long_edge_routes_around_middle_column_nodes() {
        let nodes = vec![node("1"), node("2"), node("3")];
        let edges = vec![
            ("1".into(), "2".into()),
            ("2".into(), "3".into()),
            ("1".into(), "3".into()),
        ];
        let layout = layout_plan(&nodes, &edges, GAP_Y, GAP_X);
        assert_eq!(layout.edges.len(), 3);
        let long_edge = layout.edges.iter().find(|e| e.from == "1" && e.to == "3").unwrap();
        assert!(long_edge.segments.len() >= 4);
        // 所有节点 x/y 合法有限
        for p in layout.at.values() {
            assert!(p.x.is_finite() && p.y.is_finite());
        }
    }

    #[test]
    fn cycle_and_dangling_edges_do_not_panic() {
        let nodes = vec![node("1"), node("2")];
        let edges = vec![
            ("1".into(), "2".into()),
            ("2".into(), "1".into()),
            ("1".into(), "1".into()),
            ("1".into(), "999".into()),
        ];
        let layout = layout_plan(&nodes, &edges, GAP_Y, GAP_X);
        assert_eq!(layout.at.len(), 2);
        assert_eq!(layout.edges.len(), 1);
    }

    #[test]
    fn visible_steps_folds_completed_leaves_only_in_default_filter() {
        let s1 = PlanStep { id: 1, title: "done leaf".into(), status: "done".into(), depends: vec![], ..Default::default() };
        let s2 = PlanStep { id: 2, title: "done blocker".into(), status: "done".into(), depends: vec![], ..Default::default() };
        let s3 = PlanStep { id: 3, title: "doing".into(), status: "doing".into(), depends: vec![2], ..Default::default() };
        let all = vec![s1, s2, s3];

        let (vis_default, folded) = visible_steps(&all, "");
        assert_eq!(folded, 1);
        assert_eq!(vis_default.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2, 3]);

        let (vis_all, folded_all) = visible_steps(&all, "all");
        assert_eq!(folded_all, 0);
        assert_eq!(vis_all.len(), 3);
    }

    #[test]
    fn trace_delay_matches_enter_gap_and_leave() {
        assert_eq!(trace_delay_ms(true, true), 160);
        assert_eq!(trace_delay_ms(false, true), 240);
        assert_eq!(trace_delay_ms(false, false), 120);
    }

    #[test]
    fn reveal_pan_moves_out_of_view_node_with_28px_padding() {
        // 已在视口内的节点保持原偏移
        assert_eq!(reveal_pan_for_node(100.0, 50.0, 170.0, 84.0, 1.0, 0.0, 0.0, 600.0, 400.0), (0.0, 0.0));
        // 左侧出界 -> 挪到 left=28
        assert_eq!(reveal_pan_for_node(100.0, 50.0, 170.0, 84.0, 1.0, -150.0, 0.0, 600.0, 400.0), (-72.0, 0.0));
        // 右侧/下方出界 -> 挪到 right=572, bottom=372
        assert_eq!(reveal_pan_for_node(500.0, 340.0, 170.0, 84.0, 1.0, 0.0, 0.0, 600.0, 400.0), (-98.0, -52.0));
    }

    #[test]
    fn title_clamping_and_tip_visibility() {
        let (short, trunc_short) = clamp_title_lines("短标题", 2, 10.0);
        assert_eq!(short, "短标题");
        assert!(!trunc_short);

        let (long, trunc_long) = clamp_title_lines("这是一个非常长的步骤标题用来测试多行折行与截断省略号逻辑", 2, 8.0);
        assert!(trunc_long);
        assert!(long.ends_with('…'));

        assert!(!should_show_plan_tip(1.0, false, "张三", 12.0, 0));
        assert!(should_show_plan_tip(0.75, false, "张三", 12.0, 0));
        assert!(should_show_plan_tip(1.0, true, "张三", 12.0, 0));
    }

    #[test]
    fn empty_step_note_is_treated_as_none_and_signature_tracks_structure() {
        let empty = PlanStep { id: 1, title: "a".into(), status: "todo".into(), note: Some("".into()), ..Default::default() };
        assert_eq!(step_note_non_empty(&empty), None);
        let filled = PlanStep { note: Some("等待依赖".into()), ..empty };
        assert_eq!(step_note_non_empty(&filled), Some("等待依赖"));

        let s1 = steps_signature(&[node("1"), node("2")], &[("1".into(), "2".into())]);
        let s2 = steps_signature(&[node("1"), node("2")], &[]);
        assert_ne!(s1, s2);
    }

    #[test]
    fn disconnected_swimlanes_pack_compactly_without_vertical_explosion() {
        // 复现 3 条并行泳道（类似 v3 #10 截图的 14 个可见步骤）：
        // 泳道1: P3A -> {P3B, Ops} -> P5
        // 泳道2: Img -> {Wait, Online} -> Msg
        // 泳道3: Stop -> Decide -> Probe -> {Auth, Impl} -> Deploy + Stop -> Probe 跨列边
        let ids = [
            "p3a", "p3b", "ops", "p5",
            "img", "wait", "online", "msg",
            "stop", "decide", "probe", "auth", "impl", "deploy",
        ];
        let nodes: Vec<LayoutNode> = ids.iter().map(|id| node(id)).collect();
        let edges: Vec<(String, String)> = [
            ("p3a", "p3b"), ("p3a", "ops"), ("p3b", "p5"), ("ops", "p5"),
            ("img", "wait"), ("img", "online"), ("wait", "msg"), ("online", "msg"),
            ("stop", "decide"), ("stop", "probe"), ("decide", "probe"),
            ("probe", "auth"), ("probe", "impl"), ("auth", "deploy"), ("impl", "deploy"),
        ]
        .into_iter()
        .map(|(u, v)| (u.into(), v.into()))
        .collect();

        let layout = layout_plan(&nodes, &edges, GAP_Y, GAP_X);
        assert_eq!(layout.at.len(), 14);
        assert_eq!(layout.edges.len(), 15);
        // 全部三条泳道应紧凑纵向排列，总高度 ~600px（在 0.6x 缩放下 ~385px，绝不顶满 520px）
        assert!(layout.height < 680.0, "expected compact swimlane height < 680, got {}", layout.height);

        // 泳道 1 入口/出口在对称中线，三条泳道严格自上而下不相交
        let p3a = layout.at["p3a"];
        let p3b = layout.at["p3b"];
        let ops = layout.at["ops"];
        let p5 = layout.at["p5"];
        assert!((p3a.y - (p3b.y + ops.y) * 0.5).abs() < 1.0, "p3a={} should center between p3b={} and ops={}", p3a.y, p3b.y, ops.y);
        assert!((p5.y - (p3b.y + ops.y) * 0.5).abs() < 1.0);

        let lane1_bot = ops.y.max(p3b.y) + NODE_H;
        let lane2_top = layout.at["img"].y.min(layout.at["wait"].y);
        let lane2_bot = layout.at["online"].y.max(layout.at["wait"].y) + NODE_H;
        let lane3_top = layout.at["stop"].y.min(layout.at["auth"].y);
        assert!(lane2_top >= lane1_bot + GAP_Y, "lane2_top={} should follow lane1_bot={}", lane2_top, lane1_bot);
        assert!(lane3_top >= lane2_bot + GAP_Y, "lane3_top={} should follow lane2_bot={}", lane3_top, lane2_bot);
    }

    #[test]
    fn flowing_edge_dashes_terminates_across_float_boundary_phases_and_scales() {
        // 复现 R6-A 根因：旧版 `while local < len` 在 `f32` 下 `(dist + local - shift).rem_euclid(cycle)`
        // 落到 `dash - 1 ULP` 时 `local += (dash - phase_pos)` 被舍入回原值，死循环撑爆内存直到 OOM。
        let pts = vec![(0.0f32, 0.0), (140.0, 0.0), (140.0, 96.0), (360.0, 96.0)];
        for scale in [0.4f32, 0.5, 0.6, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0] {
            let dash = (5.0 * scale).max(3.0);
            let gap = (7.0 * scale).max(3.0);
            let cycle = dash + gap;
            for step in 0..240 {
                let phase = (step as f32) * 0.137;
                let dashes = flowing_edge_dashes(&pts, dash, gap, phase);
                // 折线总长 456px，理论虚线段数不会超过 456 / cycle + 每子段最多 2 段跨界
                let max_expected = (456.0 / cycle).ceil() as usize + pts.len() * 2;
                assert!(
                    !dashes.is_empty() && dashes.len() <= max_expected,
                    "scale={scale}, phase={phase}: unexpected dash count {} (max {max_expected})",
                    dashes.len()
                );
                for ((x0, y0), (x1, y1)) in dashes {
                    assert!(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite());
                    let seg_len = (x1 - x0).hypot(y1 - y0);
                    assert!(seg_len <= dash + 0.02, "dash segment {seg_len} exceeds dash={dash}");
                }
            }
        }
        // 非法或退化输入不应 panic 或死循环
        assert!(flowing_edge_dashes(&[(0.0, 0.0), (100.0, 0.0)], f32::NAN, 7.0, 0.0).is_empty());
        assert!(flowing_edge_dashes(&[(0.0, 0.0), (100.0, 0.0)], 5.0, 7.0, f32::INFINITY).is_empty());
        assert!(flowing_edge_dashes(&[(0.0, 0.0)], 5.0, 7.0, 0.0).is_empty());
    }

    #[test]
    fn plan_tip_placement_matches_tauri_window_rules() {
        // 常规位置：水平居中于节点，上方够放（node_top - tip_h - 8 >= 4）时放节点上方 8px
        let (left, top, above) = plan_tip_placement(400.0, 220.0, 120.0, 60.0, 260.0, 70.0, 1150.0);
        assert!(above);
        assert!((left - 330.0).abs() < 0.01);
        assert!((top - 142.0).abs() < 0.01);

        // 靠近窗口顶边：above = 60 - 70 - 8 = -18 < 4 -> 放节点下方 8px
        let (left_b, top_b, above_b) = plan_tip_placement(400.0, 60.0, 120.0, 60.0, 260.0, 70.0, 1150.0);
        assert!(!above_b);
        assert!((left_b - 330.0).abs() < 0.01);
        assert!((top_b - 128.0).abs() < 0.01);

        // 临界值：above == 4.0 时仍放上方，above == 3.5 时翻到下方
        assert!(plan_tip_placement(400.0, 82.0, 120.0, 60.0, 260.0, 70.0, 1150.0).2);
        assert!(!plan_tip_placement(400.0, 81.5, 120.0, 60.0, 260.0, 70.0, 1150.0).2);

        // 靠近窗口左边：夹到 left >= 8
        let (left_l, _, _) = plan_tip_placement(20.0, 220.0, 100.0, 60.0, 280.0, 70.0, 1150.0);
        assert!((left_l - 8.0).abs() < 0.01);

        // 靠近窗口右边：夹到 right <= win_w - 8（left == 1150 - 280 - 8 = 862）
        let (left_r, _, _) = plan_tip_placement(1060.0, 220.0, 100.0, 60.0, 280.0, 70.0, 1150.0);
        assert!((left_r - 862.0).abs() < 0.01);
    }
}
