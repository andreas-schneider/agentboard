//! Board presentation of the stored prerequisite graph.

use std::collections::{HashMap, HashSet};

use crate::store::{Task, TaskDependency, TaskStatus};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardDependency {
    pub color_index: usize,
    pub step: usize,
    pub total_steps: usize,
    pub waiting_on: usize,
}

#[derive(Default)]
pub struct DependencyView {
    cards: HashMap<String, CardDependency>,
    prerequisites: HashMap<String, Vec<String>>,
    dependents: HashMap<String, Vec<String>>,
}

impl DependencyView {
    pub fn new(tasks: &[Task], edges: &[TaskDependency]) -> Self {
        let statuses: HashMap<&str, &TaskStatus> = tasks
            .iter()
            .map(|task| (task.id.as_str(), &task.status))
            .collect();
        let mut view = Self::default();
        let mut neighbors: HashMap<String, Vec<String>> = HashMap::new();
        for edge in edges {
            if !statuses.contains_key(edge.dependent_id.as_str())
                || !statuses.contains_key(edge.prerequisite_id.as_str())
            {
                continue;
            }
            view.prerequisites
                .entry(edge.dependent_id.clone())
                .or_default()
                .push(edge.prerequisite_id.clone());
            view.dependents
                .entry(edge.prerequisite_id.clone())
                .or_default()
                .push(edge.dependent_id.clone());
            neighbors
                .entry(edge.dependent_id.clone())
                .or_default()
                .push(edge.prerequisite_id.clone());
            neighbors
                .entry(edge.prerequisite_id.clone())
                .or_default()
                .push(edge.dependent_id.clone());
        }

        let mut visited = HashSet::new();
        let mut ranks = HashMap::new();
        for first in neighbors.keys() {
            if visited.contains(first) {
                continue;
            }
            let mut stack = vec![first.clone()];
            let mut members = Vec::new();
            while let Some(id) = stack.pop() {
                if visited.insert(id.clone()) {
                    stack.extend(neighbors[&id].iter().cloned());
                    members.push(id);
                }
            }
            let anchor = members.iter().min().expect("component is nonempty");
            let color_index = stable_color(anchor);
            let total_steps = members
                .iter()
                .map(|id| rank(id, &view.prerequisites, &mut ranks))
                .max()
                .unwrap_or(1);
            for id in members {
                let waiting_on = view
                    .prerequisites
                    .get(&id)
                    .map(|ids| {
                        ids.iter()
                            .filter(|prerequisite| {
                                statuses.get(prerequisite.as_str()) != Some(&&TaskStatus::Done)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                view.cards.insert(
                    id.clone(),
                    CardDependency {
                        color_index,
                        step: ranks[&id],
                        total_steps,
                        waiting_on,
                    },
                );
            }
        }
        for ids in view.prerequisites.values_mut() {
            ids.sort();
        }
        for ids in view.dependents.values_mut() {
            ids.sort();
        }
        view
    }

    pub fn card(&self, id: &str) -> Option<&CardDependency> {
        self.cards.get(id)
    }

    pub fn prerequisites(&self, id: &str) -> &[String] {
        self.prerequisites.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn dependents(&self, id: &str) -> &[String] {
        self.dependents.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn rank(
    id: &str,
    prerequisites: &HashMap<String, Vec<String>>,
    ranks: &mut HashMap<String, usize>,
) -> usize {
    if let Some(value) = ranks.get(id) {
        return *value;
    }
    let value = prerequisites
        .get(id)
        .map(|ids| {
            ids.iter()
                .map(|prerequisite| rank(prerequisite, prerequisites, ranks))
                .max()
                .unwrap_or(0)
                + 1
        })
        .unwrap_or(1);
    ranks.insert(id.to_owned(), value);
    value
}

fn stable_color(id: &str) -> usize {
    // FNV-1a keeps colors stable across runs and platforms.
    let hash = id.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    (hash % 8) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TaskStore;

    #[test]
    fn parallel_tasks_share_a_stage_and_completion_updates_waiting_count() {
        let store = TaskStore::open_in_memory().unwrap();
        let a = store.create_task("A", "", "/tmp").unwrap();
        let b = store.create_task("B", "", "/tmp").unwrap();
        let c = store.create_task("C", "", "/tmp").unwrap();
        let d = store.create_task("D", "", "/tmp").unwrap();
        for (dependent, prerequisite) in [(&b, &a), (&c, &a), (&d, &b), (&d, &c)] {
            store
                .add_dependency(&dependent.id, &prerequisite.id)
                .unwrap();
        }
        let tasks = store.list_tasks().unwrap();
        let edges = store.list_dependencies().unwrap();
        let view = DependencyView::new(&tasks, &edges);
        assert_eq!(view.card(&a.id).unwrap().step, 1);
        assert_eq!(view.card(&b.id).unwrap().step, 2);
        assert_eq!(view.card(&c.id).unwrap().step, 2);
        assert_eq!(view.card(&d.id).unwrap().step, 3);
        assert_eq!(view.card(&d.id).unwrap().total_steps, 3);
        assert_eq!(view.card(&d.id).unwrap().waiting_on, 2);
        assert_eq!(
            view.card(&a.id).unwrap().color_index,
            view.card(&d.id).unwrap().color_index
        );
        store.update_status(&b.id, TaskStatus::Done).unwrap();
        let view = DependencyView::new(&store.list_tasks().unwrap(), &edges);
        assert_eq!(view.card(&d.id).unwrap().waiting_on, 1);
    }
}
