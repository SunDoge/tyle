// Included inside native.rs. Script props and Rust-owned event tokens stay separate.
impl NativeComponents {
    pub(crate) fn element_leaf<P: for<'a> Read<'a> + Send + 'static>(
        &mut self,
        name: &str,
        mut render: impl FnMut(&mut Ui<'_>, &P) -> bool + 'static,
    ) -> Result<usize, ScriptError> {
        let index = self.registrations.len();
        self.insert::<P>(
            name,
            None,
            Renderer::Leaf(Box::new(move |ui, value| {
                let (props, action) = value.downcast_ref::<(P, String)>()?;
                render(ui, props).then(|| action.clone())
            })),
        )?;
        Ok(index)
    }
}
