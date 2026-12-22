//! Synchronous host-mediated transfer. The host owns scheduling and transport.
use super::*;

/// Checked link between a public producer and a public unary handler.
#[derive(Clone, Debug)]
pub struct Route {
    registry: u32,
    producer: usize,
    handler: usize,
}

/// Move this envelope between threads. Its handler is fixed by the host route.
#[derive(Debug)]
pub struct Message {
    handler: usize,
    payload: vm::MessagePayload,
}

impl Module {
    /// Bind before starting workers. Only the producer result crosses heaps.
    pub fn route(&self, producer: &str, handler: &str) -> Result<Route, Trap> {
        let producer = self.public_entry(producer)?;
        let handler = self.public_entry(handler)?;
        let (_, _, ty) = self.signature(producer).unwrap();
        let (_, params, _) = self.signature(handler).unwrap();
        if params != [ty] {
            return Err(Trap::SignatureMismatch);
        }
        if !self.registry().is_sendable(ty) {
            return Err(Trap::PermissionDenied);
        }
        Ok(Route {
            registry: self.registry().identity(),
            producer,
            handler,
        })
    }
}

impl Isolate<'_> {
    // Host argument encoding consumes its input and cannot be retried.
    // No borrowed script values survive this high-level call boundary.
    pub(crate) fn prepare_input(&mut self) {
        if self.vm.runtime.heap.input_pressure() {
            self.vm.runtime.collect(&[]);
        }
    }

    pub fn set_message_limits(&mut self, limits: MessageLimits) {
        self.message_limits = limits;
    }

    /// Execute a producer with this script's fuel allowance and copy its result.
    pub fn send<A: Arguments>(&mut self, route: &Route, args: A) -> Result<Message, Failure> {
        let module = self.script.module();
        if module.registry().identity() != route.registry {
            return Err(failure(Trap::InvalidHandle));
        }
        let (_, params, _) = module.signature(route.producer).unwrap();
        A::check(module.registry(), params).map_err(failure)?;
        self.prepare_input();
        let module = self.script.module();
        let values = args
            .encode(module, &mut self.vm.runtime.heap)
            .map_err(failure)?;
        let value = self
            .vm
            .call_index(route.producer, values.as_ref(), self.script.fuel)?;
        let payload = vm::MessagePayload::capture(
            module.registry(),
            &self.vm.runtime.heap,
            value,
            self.message_limits,
        )
        .map_err(failure)?;
        Ok(Message {
            handler: route.handler,
            payload,
        })
    }

    /// Consume a single envelope and run its handler using the receiver's
    /// heap, permissions and fuel. This does not wait for input.
    pub fn receive<R: for<'h> Read<'h>>(&mut self, msg: Message) -> Result<R, Failure> {
        let module = self.script.module();
        let types = module.registry();
        if msg.payload.registry_id() != types.identity() {
            return Err(failure(Trap::InvalidHandle));
        }
        let (_, params, result) = module
            .signature(msg.handler)
            .ok_or_else(|| failure(Trap::UnknownFunction))?;
        if params != [msg.payload.ty()] || R::ty(types).map_err(failure)? != result {
            return Err(failure(Trap::SignatureMismatch));
        }
        let arg = msg
            .payload
            .restore_between_calls(types, &mut self.vm.runtime, self.message_limits, &[])
            .map_err(failure)?;
        let value = self.vm.call_index(msg.handler, &[arg], self.script.fuel)?;
        R::read(Input::new(module, &self.vm.runtime.heap, value)).map_err(failure)
    }
}
