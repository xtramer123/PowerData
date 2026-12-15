//! Queries: a data source plus an ordered list of transformation steps.

use super::import::SourceSpec;
use super::table::Table;
use super::transform::Step;

#[derive(Debug, Clone)]
pub struct Query {
    pub name: String,
    pub source: SourceSpec,
    /// Raw data loaded from the source ("Origen" step).
    pub base: Table,
    pub steps: Vec<Step>,
}

/// Error produced while evaluating a query: which step failed and why.
#[derive(Debug, Clone)]
pub struct StepError {
    pub step: usize,
    pub message: String,
}

impl Query {
    pub fn new(name: impl Into<String>, source: SourceSpec, base: Table, steps: Vec<Step>) -> Self {
        Self {
            name: name.into(),
            source,
            base,
            steps,
        }
    }

    /// Evaluates the first `applied` steps (0 = only the source).
    pub fn evaluate(&self, applied: usize) -> Result<Table, StepError> {
        let mut table = self.base.clone();
        for (i, step) in self.steps.iter().take(applied).enumerate() {
            table = step.apply(&table).map_err(|message| StepError { step: i + 1, message })?;
        }
        table.name = self.name.clone();
        Ok(table)
    }

    pub fn evaluate_all(&self) -> Result<Table, StepError> {
        self.evaluate(self.steps.len())
    }

    /// Re-reads the source file.
    pub fn refresh(&mut self) -> Result<(), String> {
        self.base = self.source.load()?;
        Ok(())
    }

    /// Names used in the applied-steps list: "Origen" followed by each step label.
    pub fn step_names(&self) -> Vec<String> {
        let mut names = vec!["Origen".to_string()];
        for step in &self.steps {
            let base = step.label();
            let mut name = base.clone();
            let mut n = 1;
            while names.contains(&name) {
                n += 1;
                name = format!("{base} {n}");
            }
            names.push(name);
        }
        names
    }

    /// Formula shown in the formula bar for the given position (0 = source).
    pub fn formula(&self, position: usize) -> String {
        if position == 0 {
            return self.source.m_code();
        }
        let names = self.step_names();
        self.steps
            .get(position - 1)
            .map(|s| s.m_code(&names[position - 1]))
            .unwrap_or_default()
    }
}
