use std::sync::{Arc, RwLock, RwLockReadGuard};

use crate::sparql::QueryEvaluationError;

use crate::{RdfFusionContext, reasoning::scheme::RdfsEntailmentScheme};

#[derive(Debug, Clone)]
pub struct RdfsEntailment {
    /// The scheme used for reasoning in queries.
    inferred_scheme: Arc<RwLock<RdfsEntailmentScheme>>,
    /// The subset of the entailment scheme that should be present even if it can't be inferred.
    /// This is usually provided by the user. Defaults to [RdfsEntailmentScheme::axioms].
    static_scheme: RdfsEntailmentScheme,
}

impl RdfsEntailment {
    pub fn new(
        inferred_scheme: Option<RdfsEntailmentScheme>,
        static_scheme: Option<RdfsEntailmentScheme>,
    ) -> Self {
        let static_scheme =
            static_scheme.unwrap_or_else(|| RdfsEntailmentScheme::axioms()); // TODO: Default to None instead and only do reasoning if the schemes are there!
        let scheme = inferred_scheme
            .map(|scheme| {
                scheme
                    .merge_with(static_scheme.clone())
                    .transitive_closure()
                    .closed()
            })
            .unwrap_or_else(|| static_scheme.clone());
        Self {
            inferred_scheme: Arc::new(RwLock::new(scheme)),
            static_scheme,
        }
    }

    /// Generate a [RdfsEntailment] for the given ``context``.
    ///
    /// In most cases you want to supply a context with as few rewriting rules as possible.
    pub async fn from_context(
        static_scheme: Option<RdfsEntailmentScheme>,
        context: &RdfFusionContext,
    ) -> Result<Self, QueryEvaluationError> {
        let generated_scheme = RdfsEntailmentScheme::from_context(context).await?;
        Ok(Self::new(Some(generated_scheme), static_scheme))
    }

    /// Provides read-access to the current entailment scheme.
    pub fn scheme(&self) -> RwLockReadGuard<'_, RdfsEntailmentScheme> {
        self.inferred_scheme.read().expect("Poisoned lock.")
    }

    /// Update the current [RdfsEntailment] using the ``context``.
    pub async fn update_from_context(
        &mut self,
        context: &RdfFusionContext,
    ) -> Result<(), QueryEvaluationError> {
        let updated_scheme = RdfsEntailmentScheme::from_context(context).await?;
        let mut rw = self.inferred_scheme.write().expect("Poisoned lock.");
        *rw = updated_scheme
            .merge_with(self.static_scheme.clone())
            .transitive_closure()
            .closed();
        Ok(())
    }
}
