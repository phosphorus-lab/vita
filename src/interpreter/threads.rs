use super::*;

// RuntimeError also carries an internal, non-Send value for Result propagation.
// Only faults can escape a completed function call. Preserve their exact spans.
enum WorkerFault {
    Failure(FailureKind, Span),
    Fuel(Span),
    Stack(Span),
    Host(String, Span),
}

impl From<RuntimeError> for WorkerFault {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Failure { kind, span } => Self::Failure(kind, span),
            RuntimeError::FuelExhausted(span) => Self::Fuel(span),
            RuntimeError::StackExhausted(span) => Self::Stack(span),
            RuntimeError::CText { message, span } | RuntimeError::CBuffer { message, span } => {
                Self::Host(message, span)
            }
            RuntimeError::Propagate(_) => unreachable!("call consumed return propagation"),
        }
    }
}

impl From<WorkerFault> for RuntimeError {
    fn from(error: WorkerFault) -> Self {
        match error {
            WorkerFault::Failure(kind, span) => Self::Failure { kind, span },
            WorkerFault::Fuel(span) => Self::FuelExhausted(span),
            WorkerFault::Stack(span) => Self::StackExhausted(span),
            WorkerFault::Host(message, span) => Self::CText { message, span },
        }
    }
}

impl Interpreter<'_, '_> {
    pub(super) fn parallel(
        &mut self,
        function: usize,
        first: i128,
        second: i128,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        let program = self.program;
        let host = self.cli_host;
        let budget = std::sync::atomic::AtomicU64::new(self.fuel);
        let run = |input| {
            let mut worker = Interpreter {
                program,
                fuel: 0,
                worker_fuel: Some(&budget),
                input: &mut io::empty(),
                output: &mut |_| {},
                observations: None,
                c_library: None,
                cli_host: host,
                current: function,
                stack: StackBudget::current(),
                last_span: span,
            };
            let arg = Value::Cell(Rc::new(RefCell::new(Value::Integer(input))), false);
            let result = worker
                .call(function, vec![arg])
                .map_err(WorkerFault::from)?;
            let Value::Cell(value, _) = result else {
                unreachable!("checked i64 worker result")
            };
            Ok::<_, WorkerFault>(value.borrow().integer())
        };
        let [first, second] = std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .spawn_scoped(scope, || run(first))
                .map_err(|e| RuntimeError::CText {
                    message: format!("could not start worker: {e}"),
                    span,
                })?;
            let second = run(second);
            let first = worker.join().expect("Vita interpreter worker panicked");
            Ok::<_, RuntimeError>([first?, second?])
        })?;
        self.fuel = budget.into_inner();
        let values = [first, second]
            .into_iter()
            .map(|n| Value::Cell(Rc::new(RefCell::new(Value::Integer(n))), false))
            .collect();
        Ok(Value::CellMap(
            cell_map(CellMapStorage::Entries(values)),
            false,
        ))
    }
}
