use super::*;
use syn::{ImplItem, ItemImpl, Type};

fn variant(id: &syn::Ident) -> syn::Result<syn::Ident> {
    let mut text = String::new();
    for word in id.to_string().trim_start_matches("r#").split('_') {
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            text.extend(c.to_uppercase());
            text.push_str(chars.as_str());
        }
    }
    syn::parse_str(&text)
        .map_err(|_| syn::Error::new_spanned(id, "invalid descriptor variant name"))
}

pub fn expand(mut item: ItemImpl, adapter: Option<syn::Path>) -> syn::Result<Tokens> {
    let ty = &item.self_ty;
    let Type::Path(path) = &**ty else {
        return Err(syn::Error::new_spanned(ty, "expected a named model"));
    };
    if item.trait_.is_some() || !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(ty, "use a concrete inherent impl"));
    }
    let name = &path.path.segments.last().unwrap().ident;
    let snapshot = format_ident!("{name}Snapshot");
    let action = format_ident!("{name}Action");
    let widget = format_ident!("{name}Widget");
    let mut fields = vec![];
    let mut getters = vec![];
    let mut actions = vec![];
    let mut dispatch = vec![];
    let mut widgets = vec![];
    let mut render = vec![];
    let mut installers = vec![];
    let mut methods = vec![];
    let mut ui = None;
    for member in &mut item.items {
        let ImplItem::Fn(f) = member else { continue };
        let mut tags = vec![];
        f.attrs.retain(|a| {
            if ["property", "action", "widget"]
                .iter()
                .any(|tag| a.path().is_ident(tag))
            {
                tags.push(a.clone());
                false
            } else {
                true
            }
        });
        let Some(tag) = tags.first() else { continue };
        let sig = &f.sig;
        let invalid = || {
            syn::Error::new_spanned(
                sig,
                "expected #[property] fn(&self) -> T, #[action] fn(&mut self, ...), or #[widget] fn(&self, &mut Ui)",
            )
        };
        let mutable = tag.path().is_ident("action");
        if tags.len() != 1
            || !matches!(tag.meta, syn::Meta::Path(_))
            || sig.asyncness.is_some()
            || sig.unsafety.is_some()
            || !sig.generics.params.is_empty()
            || !matches!(sig.receiver(), Some(r) if r.reference.is_some() && r.mutability.is_some()==mutable && r.colon_token.is_none())
        {
            return Err(invalid());
        }
        let id = &sig.ident;
        if tag.path().is_ident("property") {
            let ReturnType::Type(_, ret) = &sig.output else {
                return Err(invalid());
            };
            if sig.inputs.len() != 1 {
                return Err(invalid());
            }
            fields.push(quote!(pub #id: #ret));
            getters.push(quote!(#id: self.#id()));
            continue;
        }
        if !matches!(sig.output, ReturnType::Default) {
            return Err(invalid());
        }
        let case = variant(id)?;
        let mut args = vec![];
        let result = if mutable {
            let mut types = vec![];
            let mut vars = vec![];
            for (i, arg) in sig.inputs.iter().skip(1).enumerate() {
                let FnArg::Typed(arg) = arg else {
                    return Err(invalid());
                };
                let syn::Pat::Ident(pat) = &*arg.pat else {
                    return Err(invalid());
                };
                let label = &pat.ident;
                let t = &arg.ty;
                types.push(t);
                vars.push(format_ident!("arg{i}"));
                args.push(quote!((stringify!(#label),<#t as ::tyle::Tyle>::name)));
            }
            if types.is_empty() {
                actions.push(quote!(#case));
                dispatch.push(quote!(#action::#case => self.#id()));
            } else {
                actions.push(quote!(#case(#(#types),*)));
                dispatch.push(quote!(#action::#case(#(#vars),*) => self.#id(#(#vars),*)));
            }
            &action
        } else {
            let Some(FnArg::Typed(arg)) = sig.inputs.get(1) else {
                return Err(invalid());
            };
            let Type::Reference(r) = &*arg.ty else {
                return Err(invalid());
            };
            if r.mutability.is_none() || sig.inputs.len() != 2 {
                return Err(invalid());
            }
            // A UI context can borrow the host's frame for the duration of render.
            let mut context = (*r.elem).clone();
            if let Type::Path(path) = &mut context {
                for segment in &mut path.path.segments {
                    if let syn::PathArguments::AngleBracketed(args) = &mut segment.arguments {
                        for arg in &mut args.args {
                            if let syn::GenericArgument::Lifetime(lt) = arg
                                && lt.ident == "_"
                            {
                                *lt = syn::parse_quote!('__frame);
                            }
                        }
                    }
                }
            }
            ui.get_or_insert(context);
            let installer = format_ident!("__tyle_install_{}", id);
            installers.push(quote!((#id,#installer)));
            widgets.push(quote!(#case));
            render.push(quote!(#widget::#case => self.#id(ui)));
            &widget
        };
        methods.push(quote!(::tyle::ModelMethod {
            name:stringify!(#id), variant:stringify!(#case), output:stringify!(#result),
            args:&[#(#args),*]
        }));
    }
    if fields.is_empty() {
        return Err(syn::Error::new_spanned(
            ty,
            "a model needs at least one property",
        ));
    }
    let action_impl = if actions.is_empty() {
        quote!(
            type Action = ();
            fn dispatch(&mut self, _: ()) {}
        )
    } else {
        quote!(type Action=#action; fn dispatch(&mut self,event:#action){match event {#(#dispatch),*}})
    };
    let widget_impl = if let Some(ui) = ui {
        quote!(type Widget=#widget; type Ui<'__frame>=#ui;
            fn render(&self,widget:#widget,ui:&mut Self::Ui<'_>){match widget {#(#render),*}})
    } else {
        quote!(
            type Widget = ();
            type Ui<'__frame> = ();
            fn render(&self, _: (), _: &mut ()) {}
        )
    };
    let hook = adapter.map(|adapter| quote!(#adapter! { #name, #snapshot, [#(#installers),*] }));
    let enums = [(&action, actions), (&widget, widgets)]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(n, v)| {
            quote! {
                #[derive(Clone, ::tyle::Tyle)]
                pub enum #n {#(#v),*}
            }
        });
    Ok(quote! {
        #item
        #hook
        #[derive(Clone, PartialEq, ::tyle::Tyle)]
        #[tyle(name = #name)]
        pub struct #snapshot {#(#fields),*}
        #(#enums)*
        impl ::tyle::Model for #ty {
            const NAME:&'static str=stringify!(#name);
            const METHODS:&'static [::tyle::ModelMethod]=&[#(#methods),*];
            type Snapshot=#snapshot;
            fn snapshot(&self)->#snapshot{#snapshot{#(#getters),*}}
            #action_impl
            #widget_impl
        }
    })
}
