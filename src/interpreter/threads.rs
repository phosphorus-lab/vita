use super::*;

// RuntimeError also carries an internal, non-Send value for Result propagation.
// Only faults can escape a completed function call. Preserve their exact spans.
enum WorkerFault {
    Failure(FailureKind, Span),
    Fuel(Span),
    Stack(Span),
    ClockUnavailable(Span),
    Host(String, Span),
}

impl From<RuntimeError> for WorkerFault {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Failure { kind, span } => Self::Failure(kind, span),
            RuntimeError::ClockUnavailable(span) => Self::ClockUnavailable(span),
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
            WorkerFault::ClockUnavailable(span) => Self::ClockUnavailable(span),
            WorkerFault::Fuel(span) => Self::FuelExhausted(span),
            WorkerFault::Stack(span) => Self::StackExhausted(span),
            WorkerFault::Host(message, span) => Self::CText { message, span },
        }
    }
}

type WorkerResult = Result<i128, WorkerFault>;

#[cfg(vita_host_stdlib)]
fn run_group<F>(
    run: F,
    input: Vec<i128>,
    host: Option<&host_cli::Host>,
    span: Span,
) -> Result<Vec<i128>, RuntimeError>
where
    F: Fn(i128) -> WorkerResult + Sync,
{
    use std::{ffi::c_void, panic, sync::Mutex};

    struct Group<F> {
        run: F,
        input: Vec<i128>,
        output: Mutex<Vec<Option<std::thread::Result<WorkerResult>>>>,
    }

    unsafe extern "C" fn invoke<F>(context: *const c_void, index: i64) -> i64
    where
        F: Fn(i128) -> WorkerResult + Sync,
    {
        // SAFETY: run_group owns this context through the scoped join. The
        // callback accepts only the independent selectors passed to it.
        let group = unsafe { &*context.cast::<Group<F>>() };
        let index = index as usize;
        let outcome =
            panic::catch_unwind(panic::AssertUnwindSafe(|| (group.run)(group.input[index])));
        group.output.lock().expect("Vita worker output lock")[index] = Some(outcome);
        0
    }

    unsafe extern "C" {
        fn __vita_parallel_interpreted(
            callback: usize,
            context: usize,
            values: usize,
            count: usize,
            registry: usize,
        ) -> i64;
    }
    let count = input.len();
    let group = Group {
        run,
        input,
        output: Mutex::new((0..count).map(|_| None).collect()),
    };
    let mut selectors: Vec<i64> = (0..count as i64).collect();
    // SAFETY: The Vita runtime invokes each selector once on a scoped worker.
    // It joins every spawned worker before returning,
    // returns a spawn failure before invoking any callback, and terminates
    // on an unexpected join failure. No callback panics through the ABI.
    let error = unsafe {
        __vita_parallel_interpreted(
            (invoke::<F> as *const ()).expose_provenance(),
            std::ptr::from_ref(&group).expose_provenance(),
            selectors.as_mut_ptr().expose_provenance(),
            count,
            host.map_or(0, host_cli::Host::sync_registry),
        )
    };
    if error != 0 {
        let error = io::Error::from_raw_os_error(error as i32);
        return Err(RuntimeError::CText {
            message: format!("could not start worker: {error}"),
            span,
        });
    }
    group
        .output
        .into_inner()
        .expect("Vita worker output lock")
        .into_iter()
        .map(|item| {
            item.expect("worker called")
                .expect("Vita interpreter worker panicked")
                .map_err(Into::into)
        })
        .collect()
}

#[cfg(not(vita_host_stdlib))]
fn run_group<F>(
    run: F,
    inputs: Vec<i128>,
    _: Option<&host_cli::Host>,
    span: Span,
) -> Result<Vec<i128>, RuntimeError>
where
    F: Fn(i128) -> WorkerResult + Sync,
{
    let gate = (
        std::sync::Mutex::new(None::<bool>),
        std::sync::Condvar::new(),
    );
    std::thread::scope(|scope| {
        let gate = &gate;
        let run = &run;
        let (last, others) = inputs.split_last().expect("checked nonempty group");
        let mut handles = Vec::with_capacity(others.len());
        for &input in others {
            let spawned = std::thread::Builder::new().spawn_scoped(scope, move || {
                let start = gate
                    .1
                    .wait_while(gate.0.lock().unwrap(), |v| v.is_none())
                    .unwrap();
                let enabled = start.unwrap();
                drop(start);
                enabled.then(|| run(input))
            });
            match spawned {
                Ok(handle) => handles.push(handle),
                Err(e) => {
                    *gate.0.lock().unwrap() = Some(false);
                    gate.1.notify_all();
                    return Err(RuntimeError::CText {
                        message: format!("could not start worker: {e}"),
                        span,
                    });
                }
            }
        }
        *gate.0.lock().unwrap() = Some(true);
        gate.1.notify_all();
        let last = run(*last);
        handles
            .into_iter()
            .map(|h| h.join().expect("worker panicked").expect("started worker"))
            .chain(std::iter::once(last))
            .map(|r| r.map_err(Into::into))
            .collect()
    })
}

impl Interpreter<'_, '_> {
    pub(super) fn parallel(
        &mut self,
        function: usize,
        inputs: Vec<i128>,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        if inputs.is_empty() {
            return Ok(i64_array([]));
        }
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
                auto_gpu: None,
                gpu_failed: false,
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
        let results = run_group(run, inputs, host, span)?;
        self.fuel = budget.into_inner();
        let values = results
            .into_iter()
            .map(|n| Value::Cell(Rc::new(RefCell::new(Value::Integer(n))), false))
            .collect();
        Ok(Value::CellMap(
            cell_map(CellMapStorage::Entries(values)),
            false,
        ))
    }
}
