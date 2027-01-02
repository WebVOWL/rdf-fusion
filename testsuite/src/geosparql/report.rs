use crate::geosparql::requirements::{Extension, REQUIREMENTS, Requirement};
use crate::test::TestOutcome;
use crate::testsuite::TestSuiteResult;
use std::fmt;

/// Scores below this threshold are considered zero, scores above `1 - EPSILON` are considered one.
const EPSILON: f64 = 1e-9;

/// Summarizes a run of the GeoSPARQL compliance benchmark with the metrics of the paper.
///
/// Each of the 30 requirements contributes equally to the compliance percentage. Within a
/// requirement, the score is distributed among the queries testing it. Requirement 17 is not
/// testable and is awarded to every system that answers at least one query correctly.
pub struct ComplianceReport {
    name: String,
    correct_answers: usize,
    total_queries: usize,
    requirements: Vec<RequirementScore>,
}

struct RequirementScore {
    requirement: &'static Requirement,
    correct_queries: usize,
    total_queries: usize,
    /// The fulfilled share of the requirement, between zero and one.
    score: f64,
}

impl ComplianceReport {
    /// Creates a report from the result of the benchmark's test suite. Queries that have not been
    /// run (e.g., ignored ones) count as answered incorrectly.
    pub fn new(result: &TestSuiteResult) -> Self {
        let is_correct = |id: &str| {
            result
                .results
                .get(id)
                .is_some_and(|run| matches!(run.outcome, TestOutcome::Success))
        };

        let mut requirements = REQUIREMENTS
            .iter()
            .map(|requirement| {
                let queries = requirement.queries();
                let correct_queries = queries
                    .iter()
                    .filter(|query| is_correct(&query.id))
                    .collect::<Vec<_>>();
                RequirementScore {
                    requirement,
                    correct_queries: correct_queries.len(),
                    total_queries: queries.len(),
                    score: sum(correct_queries.iter().map(|query| query.weight)),
                }
            })
            .collect::<Vec<_>>();

        let correct_answers = requirements.iter().map(|r| r.correct_queries).sum();
        let total_queries = requirements.iter().map(|r| r.total_queries).sum();
        if correct_answers > 0 {
            for score in &mut requirements {
                if !score.requirement.is_tested() {
                    score.score = 1.0;
                }
            }
        }

        Self {
            name: result.suite_name.clone(),
            correct_answers,
            total_queries,
            requirements,
        }
    }

    /// The number of correctly answered queries.
    pub fn correct_answers(&self) -> usize {
        self.correct_answers
    }

    /// The percentage of compliance with the requirements of the GeoSPARQL standard.
    pub fn compliance_percentage(&self) -> f64 {
        100.0 * mean(self.requirements.iter().map(|r| r.score))
    }
}

impl fmt::Display for ComplianceReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.name)?;
        writeln!(
            f,
            "Correct answers:      {}/{}",
            self.correct_answers, self.total_queries
        )?;
        writeln!(
            f,
            "GeoSPARQL compliance: {:.2}%",
            self.compliance_percentage()
        )?;

        writeln!(f)?;
        writeln!(
            f,
            "{:<11}{:<11}{:>7}  Support",
            "Extension", "Fulfilled", "Score"
        )?;
        for extension in Extension::ALL {
            let scores = self
                .requirements
                .iter()
                .filter(|r| r.requirement.extension == extension)
                .map(|r| r.score)
                .collect::<Vec<_>>();
            let fulfilled = scores.iter().filter(|score| **score >= 1.0 - EPSILON);
            let score = mean(scores.iter().copied());
            writeln!(
                f,
                "{extension:<11}{:<11}{:>7}  {}",
                format!("{}/{}", fulfilled.count(), scores.len()),
                format_percentage(score),
                support(score),
            )?;
        }

        writeln!(f)?;
        writeln!(
            f,
            "{:<6}{:<11}{:<9}{:>7}  Requirement",
            "Req.", "Extension", "Correct", "Score"
        )?;
        for r in &self.requirements {
            let correct = if r.requirement.is_tested() {
                format!("{}/{}", r.correct_queries, r.total_queries)
            } else {
                "-".to_owned()
            };
            writeln!(
                f,
                "{:<6}{:<11}{correct:<9}{:>7}  {}",
                format!("R{}", r.requirement.number),
                r.requirement.extension,
                format_percentage(r.score),
                r.requirement.name,
            )?;
        }
        Ok(())
    }
}

/// Unlike [`Iterator::sum`], returns positive zero for no values (instead of `-0.0`).
fn sum(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |sum, value| sum + value)
}

fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len();
    if count == 0 {
        return 0.0;
    }
    sum(values) / count as f64
}

fn format_percentage(score: f64) -> String {
    format!("{:.2}%", 100.0 * score)
}

/// The level of support, as used in Table 3 of the paper.
fn support(score: f64) -> &'static str {
    if score < EPSILON {
        "None"
    } else if score < 1.0 - EPSILON {
        "Partial"
    } else {
        "Full"
    }
}
