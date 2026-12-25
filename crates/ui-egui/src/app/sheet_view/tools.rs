//! What the sheet's tools work out (#163): the references that can be wired into rows, the failed rows
//! to retry and the running ones to cancel, and the settings of the selected rows. Each dispatches the
//! same command a card or the canvas would.
use super::*;
use crate::controls::MenuRow;
use crate::type_roles::Role;

/// A node on the sheet that can be wired into rows: anything but a row, with one output.
struct Reference {
    id: NodeId,
    title: String,
    /// Wired into every one of the targets, and into any of them.
    all: bool,
    any: bool,
    /// Why wiring it in would leave a row no mode to run in, if it would.
    misfit: Option<String>,
}

impl NodeCraftApp {
    /// The rows of the References menu: each source on the sheet, to wire into `targets` or unwire.
    /// `some`: they are the selection, called `which`; otherwise wiring reaches every row, a shared
    /// reference.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reference_rows(&self, ui: &mut egui::Ui, t: &Tokens, targets: &[NodeId], some: bool, which: &str, actions: &mut Vec<Action>) {
        let mut rows = Vec::new();
        let to = some.then(|| targets.to_vec());
        for reference in self.sheet_references(targets) {
            if !reference.all {
                let name = format!("Wire \"{}\" into {which}", reference.title);
                rows.push(match &reference.misfit {
                    None => (Icon::Plus, name, None, Action::Wire(reference.id, to.clone())),
                    Some(why) => {
                        let why = format!("No mode of the row's model would take it: {why}");
                        (Icon::Plus, format!("{name} (the model can't take it)"), Some(why), Action::Wire(reference.id, to.clone()))
                    }
                });
            }
            if reference.any {
                rows.push((Icon::Close, format!("Unwire \"{}\" from {which}", reference.title), None, Action::Unwire(reference.id, to.clone())));
            }
        }
        // As wide as its longest row, where the window has room for that.
        let longest = rows.iter().map(|(_, name, ..)| controls::width_of(ui, name, Role::Name.weight(500.0))).fold(0.0, f32::max);
        let room = (ui.ctx().content_rect().width() - t.navigation_margin * 2.0).max(t.control_height);
        let wide = (longest.ceil() + t.icon_size + t.space_s * 4.0).clamp(t.file_menu_width.min(room), room);
        ui.set_min_width(wide);
        ui.set_max_width(wide);
        if rows.is_empty() {
            ui.menu_note("The sheet has no sources to wire in. Drop images onto the sheet to add them.");
        }
        egui::ScrollArea::vertical().max_height(t.card_preview_height).show(ui, |ui| {
            for (icon, name, why_not, action) in rows {
                let row = MenuRow { icon: Some(icon), name: &name, why_not: why_not.as_deref(), ..Default::default() };
                if row.show(ui, t).clicked() {
                    actions.push(action);
                    ui.close();
                }
            }
        });
    }

    /// The rows "Retry failed" runs (`sheet_cmds::batch::retry_failed`), the rows queued or
    /// running, and how many failed rows it leaves for the person: a held paid result, or a job
    /// that may already have been charged.
    pub(super) fn retry_and_running(&self, rows: &Rows) -> (Vec<NodeId>, Vec<NodeId>, usize) {
        let Some(runs) = &self.runs else { return (Vec::new(), Vec::new(), 0) };
        // One pass over the jobs and held results, not one per row.
        let holds = nodecraft_engine::sheet_cmds::batch::RetryHolds::of(self.canvas, runs.jobs(), runs.held(), runs.possibly_charged());
        let running: Vec<NodeId> = rows.rows.iter().filter(|row| holds.running.contains(&row.id)).map(|row| row.id).collect();
        let failed: BTreeSet<NodeId> = rows.rows.iter().filter(|row| runs.failure(self.canvas, row.id).is_some()).map(|row| row.id).collect();
        let left = failed.iter().filter(|row| !holds.running.contains(row) && (holds.held.contains(row) || holds.maybe_charged.contains(row))).count();
        // Only look through the sheet when there is something to retry.
        if failed.is_empty() && !rows.rows.iter().any(|row| row.result == "partial") {
            return (Vec::new(), running, left);
        }
        let retry = self
            .session
            .document()
            .canvases()
            .get(&self.canvas)
            .map(|sheet| nodecraft_engine::sheet_cmds::batch::retry_failed(sheet, &failed, &holds))
            .unwrap_or_default();
        (retry, running, left)
    }

    /// The sheet's nodes that can be references, with whether each is wired into `targets`.
    fn sheet_references(&self, targets: &[NodeId]) -> Vec<Reference> {
        let Some(sheet) = self.session.document().canvases().get(&self.canvas) else { return Vec::new() };
        let targets: BTreeSet<NodeId> = targets.iter().copied().collect();
        let mut found: Vec<&Node> =
            sheet.nodes().values().filter(|node| !nodecraft_nodes::generation::is_generation(&node.kind) && node.outputs.len() == 1).collect();
        found.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y).then(a.id.cmp(&b.id)));
        found
            .into_iter()
            .map(|node| {
                let reached: BTreeSet<NodeId> =
                    sheet.edges().values().filter(|edge| edge.from.node == node.id && targets.contains(&edge.to.node)).map(|edge| edge.to.node).collect();
                // Checked on the first target it isn't wired into yet: rows mostly share a model.
                let next = targets.iter().find(|row| !reached.contains(row)).and_then(|row| sheet.nodes().get(row));
                Reference {
                    id: node.id,
                    title: line(&card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()))),
                    all: !targets.is_empty() && reached.len() == targets.len(),
                    any: !reached.is_empty(),
                    misfit: next.and_then(|row| self.reference_misfit(sheet, node, row)),
                }
            })
            .collect()
    }

    /// Why wiring `reference` into `row` would leave the row's model no mode to run in: its
    /// input roles and counts, checked as a quote checks them (#162), on the input the wire would
    /// take (the row's first input of the reference's modality).
    fn reference_misfit(&self, sheet: &Canvas, reference: &Node, row: &Node) -> Option<String> {
        let [output] = reference.outputs.as_slice() else { return None };
        let Some(port) = row.inputs.iter().find(|port| port.port_type.modality == output.port_type.modality) else {
            return Some(format!("it has no {:?} input", output.port_type.modality));
        };
        let contract = row_contract(&self.session, row)?;
        let port = sheet.nodes().get(&row.id)?.inputs.iter().find(|input| input.name == port.name)?.name.as_str();
        crate::app::generate::misfit(&self.session, sheet, &contract, row, Some(port))
    }

    /// Stops `rows` on the open sheet for the rest of their runs: their queued and running jobs are
    /// asked to stop, and nothing more of them is sent.
    pub(in crate::app) fn cancel_rows(&mut self, rows: &[NodeId]) -> Result<(), Error> {
        let canvas = self.canvas;
        let Some(runs) = self.runs.as_mut() else { return Err(Error::new(ErrorKind::Unsupported, "nothing is running")) };
        let rows: BTreeSet<NodeId> = rows.iter().copied().collect();
        // A row that ended meanwhile has nothing to stop; the rest still are.
        if runs.stop_cards(canvas, &rows) { Ok(()) } else { Err(Error::new(ErrorKind::NotFound, "those rows have nothing queued or running")) }
    }

    /// The row settings panel for the selected rows, while it is open: the canvas's bulk
    /// parameter panel (#473), generated from the rows' parameter contracts, with Mixed for a
    /// setting they don't share. One row is edited with `node.param_set`, several with
    /// `node.params_set_bulk`; Change model opens the model picker.
    pub(super) fn sheet_settings(&mut self, ui: &mut egui::Ui, enabled: bool, t: &Tokens) {
        let ids: BTreeSet<NodeId> = self.selection.nodes().clone();
        if !self.sheet.settings || ids.is_empty() {
            return;
        }
        let place = crate::bulk::Place::sheet(self.sheet_area(ui.ctx().content_rect(), t).top() + t.control_height + t.space_s);
        let (_, request) = self.bulk.show_as(ui, &self.session, self.canvas, &ids, enabled, &place, t);
        let Some(request) = request.filter(|_| enabled) else { return };
        let result = match request {
            crate::bulk::Intent::Parameters(params) => match params["ids"].as_array().map(Vec::as_slice) {
                Some([id]) => self
                    .session
                    .dispatch("node.param_set", &json!({"canvas": params["canvas"], "id": id, "name": params["name"], "value": params["value"]}))
                    .map(|_| ()),
                _ => self.session.dispatch("node.params_set_bulk", &params).map(|_| ()),
            },
            crate::bulk::Intent::OpenModel { canvas, exact_ids, revision } => self.open_model_picker(canvas, exact_ids, revision),
        };
        match result {
            Ok(()) => self.notice = None,
            Err(error) => {
                self.bulk.failed(error.message.clone());
                self.notice = self.notices.error(error.message);
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many row contracts the sheet has read, so tests can check it reads one per model.
    pub(in crate::app) static CONTRACTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A row's parameter contract (#162), which rows of one kind and model share.
pub(super) fn row_contract(session: &Session, node: &Node) -> Option<Arc<nodecraft_nodes::NodeContract>> {
    #[cfg(test)]
    CONTRACTS_READ.with(|read| read.set(read.get().saturating_add(1)));
    session.kinds().get(&node.kind).ok()?.instance_contract(node).ok().map(Arc::new)
}

/// The aspect-ratio setting in `contract`, found by meaning (#162): what the card's toolbar offers
/// as Aspect. `None` when the model has none. [`Aspect::of`] reads a row's own value.
pub(super) fn aspect_in(contract: &nodecraft_nodes::NodeContract) -> Option<Aspect> {
    let name = crate::card::generate::Roles::of(contract).aspect?;
    let spec = contract.parameter_groups().flat_map(|group| group.schema.params.iter()).find(|spec| spec.name == name)?;
    let nodecraft_types::ParamControl::Choice { options } = &spec.control else { return None };
    let default = match spec.default.as_ref() {
        Some(Value::Text(value)) => value.clone(),
        _ => String::new(),
    };
    Some(Aspect { name, options: options.iter().map(|option| (option.value.clone(), option.label.clone())).collect(), current: default.clone(), default })
}

/// Why no mode of the row's model takes what is wired into it, if none does: references are
/// checked against the model's input roles and counts as they would be when it is quoted.
pub(super) fn wiring_problem(session: &Session, sheet: &Canvas, contract: &nodecraft_nodes::NodeContract, node: &Node) -> Option<String> {
    crate::app::generate::misfit(session, sheet, contract, node, None)
}
