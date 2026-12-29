//! Host-owned roots for state implemented by a script.
use super::*;

/// A struct reference returned by a public factory. Valid only in its original isolate.
#[derive(Clone)]
pub struct Instance {
    module: Module,
    root: Persistent<Value>,
    owner: Type,
}

/// A checked, bound method. Reuse it across calls and collections.
pub struct Method<A, R> {
    object: Instance,
    readonly: std::sync::OnceLock<Persistent<Value>>,
    id: usize,
    receiver: Type,
    marker: PhantomData<fn(A) -> R>,
}

impl Session<'_> {
    pub fn instantiate<A: Arguments>(
        &mut self,
        factory: &str,
        args: A,
        fuel: u64,
    ) -> Result<Instance, Failure> {
        let module = self.script.module();
        let id = module.public_entry(factory).map_err(failure)?;
        let (_, params, result) = module.signature(id).unwrap();
        let types = module.registry();
        A::check(types, params).map_err(failure)?;
        let Some(Kind::Ref(owner) | Kind::MutRef(owner)) =
            types.descriptor(result).map(|d| &d.kind)
        else {
            return Err(failure(Trap::SignatureMismatch));
        };
        if !matches!(
            types.descriptor(*owner).map(|d| &d.kind),
            Some(Kind::Struct(_))
        ) {
            return Err(failure(Trap::SignatureMismatch));
        }
        self.prepare_input();
        let inputs = args
            .encode(module, &mut self.vm.runtime.heap)
            .map_err(failure)?;
        let value = self.vm.call_index(id, inputs.as_ref(), fuel)?;
        Ok(Instance {
            module: module.clone(),
            root: self.vm.persist(value).map_err(failure)?,
            owner: *owner,
        })
    }
}

impl Instance {
    fn contract(&self, name: &str) -> Option<Type> {
        let types = self.module.registry();
        let ty = types.lookup(name)?;
        let Kind::Interface(cases) = &types.descriptor(ty)?.kind else {
            return None;
        };
        cases
            .iter()
            .any(|v| v.fields.first().is_some_and(|f| f.1 == self.root.ty()))
            .then_some(ty)
    }
    pub fn implements(&self, name: &str) -> bool {
        self.contract(name).is_some()
    }

    /// Require membership and a declared method in addition to public visibility.
    pub fn interface_method<A: Arguments, R: Tyle>(
        &self,
        contract: &str,
        name: &str,
    ) -> Result<Method<A, R>, Trap> {
        let ty = self.contract(contract).ok_or(Trap::SignatureMismatch)?;
        if !self.module.registry().methods(ty).any(|m| m.name == name) {
            return Err(Trap::UnknownFunction);
        }
        self.method(name)
    }

    pub fn method<A: Arguments, R: Tyle>(&self, name: &str) -> Result<Method<A, R>, Trap> {
        let types = self.module.registry();
        let info = types
            .methods(self.owner)
            .find(|m| m.name == name)
            .ok_or(Trap::UnknownFunction)?;
        if !info.public {
            return Err(Trap::PermissionDenied);
        }
        let key = format!("{}${name}", types.name(self.owner));
        let id = self.module.entry_index(&key)?;
        let (_, params, output) = self.module.signature(id).unwrap();
        let (&receiver, params) = params.split_first().ok_or(Trap::SignatureMismatch)?;
        A::check(types, params)?;
        if R::ty(types)? != output {
            return Err(Trap::SignatureMismatch);
        }
        if receiver != self.owner
            && receiver != self.root.ty()
            && !matches!(types.descriptor(receiver).map(|d|&d.kind),Some(Kind::Ref(t)) if *t==self.owner)
        {
            return Err(Trap::PermissionDenied);
        }
        Ok(Method {
            object: self.clone(),
            readonly: Default::default(),
            id,
            receiver,
            marker: PhantomData,
        })
    }
}

impl<A: Arguments, R: for<'h> Read<'h>> Method<A, R> {
    fn prepare<'a>(
        &self,
        session: &mut Session,
        args: A,
        fuel: &mut u64,
        stack: &'a mut [Value; 9],
    ) -> Result<std::borrow::Cow<'a, [Value]>, Trap> {
        let module = &self.object.module;
        if !Arc::ptr_eq(&module.0, &session.script.module().0) {
            return Err(Trap::InvalidHandle);
        }
        session.prepare_input();
        let heap = &mut session.vm.runtime.heap;
        let root = *self.object.root;
        heap.validate(module.registry(), root)?;
        let receiver = if self.receiver == root.ty() {
            root
        } else if self.receiver == self.object.owner {
            heap.read_ref(module.registry(), root, fuel)?
        } else if let Some(view) = self.readonly.get() {
            **view
        } else {
            let view = heap.readonly_ref(module.registry(), root, self.receiver, fuel)?;
            let _ = self.readonly.set(heap.persist(view)?);
            view
        };
        let inputs = args.encode(module, heap)?;
        let args = inputs.as_ref();
        // The standard Arguments tuples have at most eight elements.
        if args.len() < stack.len() {
            stack[0] = receiver;
            stack[1..=args.len()].copy_from_slice(args);
            Ok(std::borrow::Cow::Borrowed(&stack[..=args.len()]))
        } else {
            let mut values = Vec::with_capacity(args.len() + 1);
            values.push(receiver);
            values.extend_from_slice(args);
            Ok(std::borrow::Cow::Owned(values))
        }
    }
    pub fn call(&self, session: &mut Session, args: A, mut fuel: u64) -> Result<R, Failure> {
        let mut stack = [Value::I64(0); 9];
        let inputs = self
            .prepare(session, args, &mut fuel, &mut stack)
            .map_err(failure)?;
        let value = session.vm.call_index(self.id, &inputs, fuel)?;
        R::read(Input::new(
            &self.object.module,
            &session.vm.runtime.heap,
            value,
        ))
        .map_err(failure)
    }
    /// Dropping this future cancels the invocation and its child tasks.
    pub async fn call_async(
        &self,
        session: &mut Session<'_>,
        args: A,
        mut fuel: u64,
    ) -> Result<R, Failure> {
        let mut stack = [Value::I64(0); 9];
        let inputs = self
            .prepare(session, args, &mut fuel, &mut stack)
            .map_err(failure)?;
        let value = session
            .vm
            .task_index(self.id, &inputs, fuel)
            .drive()
            .await?;
        R::read(Input::new(
            &self.object.module,
            &session.vm.runtime.heap,
            value,
        ))
        .map_err(failure)
    }
}

/// A session-owned invocation. Dropping this handle discards interest in its
/// result. Use Session::cancel to stop the computation early.
pub struct TaskHandle<R> {
    ticket: vm::TaskTicket,
    marker: PhantomData<fn() -> R>,
}
impl<R> TaskHandle<R> {
    pub fn is_finished(&self) -> bool {
        self.ticket.is_finished()
    }
}

use std::task::{Context, Poll};
impl Session<'_> {
    /// Schedule a bound method without borrowing the session across a wait.
    pub fn spawn<A: Arguments, R: for<'h> Read<'h>>(
        &mut self,
        method: &Method<A, R>,
        args: A,
        mut fuel: u64,
    ) -> Result<TaskHandle<R>, Failure> {
        let mut stack = [Value::I64(0); 9];
        let inputs = method
            .prepare(self, args, &mut fuel, &mut stack)
            .map_err(failure)?;
        let ticket = self.vm.spawn_index(method.id, &inputs, fuel)?;
        Ok(TaskHandle {
            ticket,
            marker: PhantomData,
        })
    }
    pub fn spawn_function<R: for<'h> Read<'h>>(
        &mut self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<TaskHandle<R>, Failure> {
        let entry = self
            .script
            .module()
            .function::<_, R>(name)
            .map_err(failure)?;
        self.prepare_input();
        let inputs = entry.prepare(&mut self.vm, args)?;
        let ticket = self.vm.spawn_index(entry.id, inputs.as_ref(), fuel)?;
        Ok(TaskHandle {
            ticket,
            marker: PhantomData,
        })
    }
    /// Return the number of completions, including traps. Each result is
    /// independent and can be inspected with task_result.
    pub fn poll_tasks(&mut self, cx: &mut Context<'_>, budget: u64) -> usize {
        self.vm.poll_tasks(cx, budget)
    }
    pub fn poll_task<R: for<'h> Read<'h>>(
        &mut self,
        handle: &TaskHandle<R>,
        cx: &mut Context<'_>,
        budget: u64,
    ) -> Poll<Result<R, Failure>> {
        let value = self.vm.poll_task(&handle.ticket, cx, budget);
        self.decode_task(value)
    }
    pub fn task_result<R: for<'h> Read<'h>>(
        &self,
        handle: &TaskHandle<R>,
    ) -> Poll<Result<R, Failure>> {
        self.decode_task(self.vm.task_result(&handle.ticket))
    }
    fn decode_task<R: for<'h> Read<'h>>(
        &self,
        poll: Poll<Result<Value, Failure>>,
    ) -> Poll<Result<R, Failure>> {
        poll.map(|r| {
            r.and_then(|v| {
                R::read(Input::new(self.script.module(), &self.vm.runtime.heap, v)).map_err(failure)
            })
        })
    }
    pub fn cancel<R>(&mut self, handle: &TaskHandle<R>) -> bool {
        self.vm.cancel_task(&handle.ticket)
    }
    pub fn cancel_tasks(&mut self) {
        self.vm.cancel_tasks();
    }
}

impl Drop for Isolate<'_> {
    fn drop(&mut self) {
        self.cancel_tasks();
    }
}
