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
fn run_pair<F>(
    run: F,
    input: [i128; 2],
    host: Option<&host_cli::Host>,
    span: Span,
) -> Result<[i128; 2], RuntimeError>
where
    F: Fn(i128) -> WorkerResult + Sync,
{
    use std::{ffi::c_void, panic, sync::Mutex};

    struct Pair<F> {
        run: F,
        input: [i128; 2],
        output: Mutex<[Option<std::thread::Result<WorkerResult>>; 2]>,
    }

    unsafe extern "C" fn invoke<F>(context: *const c_void, index: i64) -> i64
    where
        F: Fn(i128) -> WorkerResult + Sync,
    {
        // SAFETY: run_pair owns this context through the scoped join. The
        // callback accepts only the two independent selectors passed to it.
        let pair = unsafe { &*context.cast::<Pair<F>>() };
        let index = index as usize;
        let outcome =
            panic::catch_unwind(panic::AssertUnwindSafe(|| (pair.run)(pair.input[index])));
        pair.output.lock().expect("Vita worker output lock")[index] = Some(outcome);
        0
    }

    unsafe extern "C" {
        fn __vita_parallel_interpreted(
            callback: usize,
            context: usize,
            values: usize,
            registry: usize,
        ) -> i64;
    }
    let pair = Pair {
        run,
        input,
        output: Mutex::new([None, None]),
    };
    let mut selectors = [0i64, 1];
    // SAFETY: The Vita runtime invokes each selector once on a scoped worker.
    // It joins the spawned worker before returning any successful result,
    // returns a spawn failure before invoking either callback, and terminates
    // on an unexpected join failure. No callback panics through the ABI.
    let error = unsafe {
        __vita_parallel_interpreted(
            (invoke::<F> as *const ()).expose_provenance(),
            std::ptr::from_ref(&pair).expose_provenance(),
            selectors.as_mut_ptr().expose_provenance(),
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
    let [first, second] = pair.output.into_inner().expect("Vita worker output lock");
    let first = first
        .expect("first Vita worker called")
        .expect("Vita interpreter worker panicked");
    let second = second
        .expect("second Vita worker called")
        .expect("Vita interpreter worker panicked");
    Ok([first?, second?])
}

#[cfg(not(vita_host_stdlib))]
fn run_pair<F>(
    run: F,
    [first, second]: [i128; 2],
    _: Option<&host_cli::Host>,
    span: Span,
) -> Result<[i128; 2], RuntimeError>
where
    F: Fn(i128) -> WorkerResult + Sync,
{
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .spawn_scoped(scope, || run(first))
            .map_err(|e| RuntimeError::CText {
                message: format!("could not start worker: {e}"),
                span,
            })?;
        let second = run(second);
        let first = worker.join().expect("Vita interpreter worker panicked");
        Ok([first?, second?])
    })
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
        let [first, second] = run_pair(run, [first, second], host, span)?;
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
