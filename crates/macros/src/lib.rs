//! Rust bindings generate ordinary Tyle declarations and explicit grants.
mod imports;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{
    Data, DeriveInput, Fields, FnArg, Item, ReturnType, Signature, TraitItem, parse_macro_input,
};

fn default_suffix(attrs: &[syn::Attribute]) -> syn::Result<String> {
    use syn::{Expr, Lit};
    let mut suffix = String::new();
    for attr in attrs.iter().filter(|a| a.path().is_ident("tyle")) {
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("default") || !suffix.is_empty() {
                return Err(meta.error("expected one default = literal"));
            }
            let expr: Expr = meta.value()?.parse()?;
            let (value, negative) = match &expr {
                Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => (&*u.expr, true),
                _ => (&expr, false),
            };
            let literal = match value {
                Expr::Lit(l) => match &l.lit {
                    Lit::Int(n) => n.base10_digits().to_owned(),
                    Lit::Float(n) => n.base10_digits().to_owned(),
                    Lit::Bool(b) if !negative => b.value.to_string(),
                    Lit::Str(s) if !negative => serde_json::to_string(&s.value())
                        .unwrap()
                        .replace('$', "\\u0024"),
                    _ => return Err(meta.error("expected a number, boolean or string")),
                },
                Expr::Array(a) if !negative && a.elems.is_empty() => "[]".into(),
                Expr::Path(p) if !negative && p.path.is_ident("None") => ".None".into(),
                _ => return Err(meta.error("expected a literal, [] or None")),
            };
            suffix = format!(" = {}{}", if negative { "-" } else { "" }, literal);
            Ok(())
        })?;
    }
    Ok(suffix)
}

#[proc_macro_derive(Tyle, attributes(tyle))]
pub fn derive(input: TokenStream) -> TokenStream {
    let item = parse_macro_input!(input as DeriveInput);
    expand_derive(item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
fn expand_derive(item: DeriveInput) -> syn::Result<Tokens> {
    let name = &item.ident;
    let mut marker = "";
    let mut rename: Option<syn::Ident> = None;
    for attr in item.attrs.iter().filter(|a| a.path().is_ident("tyle")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("name") && rename.is_none() {
                rename = Some(meta.value()?.parse()?);
                return Ok(());
            }
            if meta.path.is_ident("opaque") && marker.is_empty() {
                marker = "opaque";
                return Ok(());
            }
            if !meta.path.is_ident("eq") || !marker.is_empty() {
                return Err(meta.error("expected one of #[tyle(eq)] or #[tyle(opaque)]"));
            }
            marker = "#[derive(Eq)] ";
            Ok(())
        })?;
    }
    let schema_name = rename.as_ref().unwrap_or(name);
    if marker == "opaque" {
        if !item.generics.params.is_empty() || !matches!(item.data, Data::Struct(_) | Data::Enum(_))
        {
            return Err(syn::Error::new_spanned(
                name,
                "opaque requires a concrete struct or enum",
            ));
        }
        return Ok(quote! {
            impl ::tyle::Opaque for #name {
                const NAME: &'static str = stringify!(#schema_name);
            }
        });
    }
    let lifetime = match item.generics.params.iter().collect::<Vec<_>>().as_slice() {
        [] => None,
        [syn::GenericParam::Lifetime(p)] if p.bounds.is_empty() => Some(&p.lifetime),
        _ => {
            return Err(syn::Error::new_spanned(
                item.generics,
                "derive supports concrete types and types with one unbounded lifetime",
            ));
        }
    };
    let (impl_generics, type_generics, _) = item.generics.split_for_impl();
    let read_lifetime: syn::Lifetime = lifetime
        .cloned()
        .unwrap_or_else(|| syn::parse_quote!('__tyle_read));
    let schema_type = if lifetime.is_some() {
        quote!(#name<'static>)
    } else {
        quote!(Self)
    };
    let docs = declaration_docs(&item.attrs, "");
    let is_enum = matches!(item.data, Data::Enum(_));
    let cases = match item.data {
        Data::Struct(s) if matches!(s.fields, Fields::Named(_)) => {
            vec![(schema_name.clone(), s.fields, String::new())]
        }
        Data::Enum(e) => e
            .variants
            .into_iter()
            .map(|v| (v.ident, v.fields, declaration_docs(&v.attrs, "")))
            .collect(),
        _ => {
            return Err(syn::Error::new_spanned(
                name,
                "expected a named-field struct or enum",
            ));
        }
    };
    let mut writes = vec![];
    let mut reads = vec![];
    let mut declarations = vec![];
    let mut dependencies = vec![];
    let mut checks = vec![];
    let count = cases.len();
    for (tag, (variant, fields, variant_docs)) in cases.into_iter().enumerate() {
        let path = if is_enum {
            quote!(Self::#variant)
        } else {
            quote!(Self)
        };
        let (open, close, shape) = match fields {
            Fields::Named(_) => ("{", "}", quote!(Named)),
            Fields::Unnamed(_) => ("(", ")", quote!(Tuple)),
            Fields::Unit => ("", "", quote!(Unit)),
        };
        let mut names = vec![];
        let mut values = vec![];
        let mut decls = vec![];
        let mut ids = vec![];
        let mut metadata = vec![];
        let n = fields.len();
        for (i, field) in fields.iter().enumerate() {
            let id = format_ident!("value_{}", i);
            let ty = &field.ty;
            let field_docs = declaration_docs(&field.attrs, "");
            let default = default_suffix(&field.attrs)?;
            if field.ident.is_none() && !default.is_empty() {
                return Err(syn::Error::new_spanned(
                    field,
                    "defaults require named fields",
                ));
            }
            dependencies.push(quote!(types.add::<#ty>();));
            let key = field
                .ident
                .as_ref()
                .map_or_else(|| i.to_string(), ToString::to_string);
            let prefix = if field.ident.is_some() {
                format!("{key}:")
            } else {
                String::new()
            };
            let member = field.ident.as_ref().map(|ident| quote!(#ident:));
            names.push(quote!(#member #id));
            values.push(quote!(#member fields.read::<#ty>()?));
            ids.push(id);
            decls.push(quote!(
                format!("{}{}{}{}{}",#field_docs, if public && !#is_enum { "pub " } else { "" }, #prefix,<#ty as ::tyle::Tyle>::name(),#default)
            ));
            metadata.push(quote!{
                if case.fields[#i].0!=#key || case.fields[#i].1!=<#ty as ::tyle::Tyle>::ty(types)? {return Err(::tyle::Trap::SignatureMismatch);}
            });
        }
        let construct = |xs: &[Tokens]| match fields {
            Fields::Named(_) => quote!(#path {#(#xs),*}),
            Fields::Unnamed(_) => quote!(#path (#(#xs),*)),
            Fields::Unit => quote!(#path),
        };
        let pattern = construct(&names);
        let body = construct(&values);
        writes.push(quote!(#pattern=>{
            let values=[#(::tyle::Tyle::write(#ids,module,heap)?),*];
            heap.pack(module.registry(),ty,#tag,&values)
        }));
        reads.push(quote!(#tag=>Ok(#body)));
        checks.push(quote!{
            let case=&cases[#tag];
            if case.name!=stringify!(#variant)||case.shape!=::tyle::vm::Shape::#shape||case.fields.len()!=#n{return Err(::tyle::Trap::SignatureMismatch)}
            #(#metadata)*
        });
        declarations.push(quote!({
            let fields:[String;#n]=[#(#decls),*];
            format!("{}{}{}{}{}",#variant_docs,stringify!(#variant),#open,fields.join(","),#close)
        }));
    }
    let declaration = if is_enum {
        quote!(format!(
            "enum {} {{ {} }}",
            stringify!(#schema_name),
            cases.join(",")
        ))
    } else {
        quote!(format!("struct {}", cases[0]))
    };
    let kind = if is_enum {
        quote!(Enum)
    } else {
        quote!(Struct)
    };
    Ok(quote! {
        impl #impl_generics ::tyle::Tyle for #name #type_generics {
            fn name()->String{stringify!(#schema_name).into()}
            fn dependencies(types:&mut ::tyle::Declarations){#(#dependencies)*}
            fn matches_name(name:&str)->bool{name==stringify!(#schema_name)}
            fn declaration()->String{let public = false; let cases:[String;#count]=[#(#declarations),*]; format!("{}{}{}",#docs,#marker,#declaration)}
            fn public_declaration()->String{
                let public = true;
                let cases:[String;#count]=[#(#declarations),*];
                format!("{}{}pub {}",#docs,#marker, #declaration)
            }
            fn ty(types:&::tyle::Registry)->::std::result::Result<::tyle::Type,::tyle::Trap>{
                struct SchemaSite;
                ::tyle::SchemaGuard::check::<#schema_type, SchemaSite>(types, || {
                    let ty=types.lookup(stringify!(#schema_name)).ok_or(::tyle::Trap::SignatureMismatch)?;
                    let desc=types.descriptor(ty).ok_or(::tyle::Trap::SignatureMismatch)?;
                    let cases=desc.variants();
                    if !matches!(desc.kind,::tyle::Kind::#kind(_))||cases.len()!=#count{return Err(::tyle::Trap::SignatureMismatch)}
                    #(#checks)*
                    Ok(ty)
                })
            }
            fn write(self,module:&::tyle::Module,heap:&mut ::tyle::Heap)->::std::result::Result<::tyle::Value,::tyle::Trap>{
                let ty=<Self as ::tyle::Tyle>::ty(module.registry())?;
                match self {#(#writes),*}
            }
        }
        impl<#read_lifetime> ::tyle::Read<#read_lifetime> for #name #type_generics{
            fn read(input: ::tyle::Input<#read_lifetime>)->::std::result::Result<Self,::tyle::Trap>{
                <Self as ::tyle::Read<#read_lifetime>>::read_checked(input.check::<Self>()?)
            }
            fn read_checked(input: ::tyle::CheckedInput<#read_lifetime, Self>)->::std::result::Result<Self,::tyle::Trap>{
                let mut fields = input.into_input().fields()?;
                match fields.tag() {#(#reads,)*_=>Err(::tyle::Trap::InvalidVariant)}
            }
        }
    })
}

#[proc_macro_attribute]
pub fn export(attr: TokenStream, input: TokenStream) -> TokenStream {
    let trailing = attr.to_string() == "trailing";
    if !attr.is_empty() && !trailing {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "expected export or export(trailing)",
        )
        .into_compile_error()
        .into();
    }
    let mut item = parse_macro_input!(input as Item);
    let generated = match &item {
        Item::Fn(f) if !trailing || f.sig.asyncness.is_none() => {
            function(&f.sig, &f.vis, trailing, &f.attrs)
        }
        Item::Trait(t) if !trailing => interface(t),
        Item::Impl(i) if !trailing => opaque_methods(i),
        _ => Err(syn::Error::new_spanned(
            &item,
            "expected function, trait or inherent impl",
        )),
    }
    .unwrap_or_else(syn::Error::into_compile_error);
    let strip = |sig: &mut Signature| {
        for arg in &mut sig.inputs {
            if let FnArg::Typed(a) = arg {
                a.attrs.retain(|a| !a.path().is_ident("tyle"));
            }
        }
    };
    match &mut item {
        Item::Fn(f) => strip(&mut f.sig),
        Item::Impl(i) => {
            for member in &mut i.items {
                if let syn::ImplItem::Fn(f) = member
                    && matches!(f.vis, syn::Visibility::Public(_))
                {
                    f.attrs.retain(|a| !a.path().is_ident("tyle"));
                    strip(&mut f.sig);
                }
            }
        }
        Item::Trait(t) => {
            for member in &mut t.items {
                if let TraitItem::Fn(f) = member {
                    strip(&mut f.sig);
                }
            }
        }
        _ => {}
    }
    quote!(#item #generated).into()
}

struct Params<'a> {
    args: Vec<&'a syn::Type>,
    ret: syn::Type,
    names: Vec<String>,
    defaults: Vec<String>,
}
fn params(sig: &Signature, method: bool, allow_async: bool) -> syn::Result<Params<'_>> {
    let bad = || {
        syn::Error::new_spanned(
            sig,
            "expected a concrete safe function, or a synchronous &self method",
        )
    };
    if !sig.generics.params.is_empty()
        || sig.unsafety.is_some()
        || sig.variadic.is_some()
        || !allow_async && sig.asyncness.is_some()
    {
        return Err(bad());
    }
    let ret = match &sig.output {
        ReturnType::Type(_, ty) => (**ty).clone(),
        ReturnType::Default => syn::parse_quote!(()),
    };
    let mut inputs = sig.inputs.iter();
    if method
        && !matches!(inputs.next(),Some(FnArg::Receiver(r)) if r.reference.is_some()&&r.mutability.is_none())
    {
        return Err(bad());
    }
    let mut args = vec![];
    let mut names = vec![];
    let mut defaults = vec![];
    for (i, arg) in inputs.enumerate() {
        let FnArg::Typed(arg) = arg else {
            return Err(bad());
        };
        args.push(&*arg.ty);
        defaults.push(default_suffix(&arg.attrs)?);
        names.push(match &*arg.pat {
            syn::Pat::Ident(p) => p.ident.to_string().trim_start_matches("r#").to_owned(),
            _ => format!("arg{i}"),
        });
    }
    Ok(Params {
        args,
        ret,
        names,
        defaults,
    })
}
// A reference may point into the borrowed receiver or an input arena.
// End the shared borrow before writing the result back into the heap.
fn write_output(ret: &syn::Type) -> Tokens {
    if let syn::Type::Reference(r) = ret {
        if matches!(&*r.elem, syn::Type::Slice(_)) {
            return quote!({
                let owned = result.to_vec();
                heap.bytes(&owned)
            });
        }
        return quote!({
            let owned = result.to_owned();
            ::tyle::Tyle::write(owned, &module, heap)
        });
    }
    quote!(::tyle::Tyle::write(result, &module, heap))
}
fn declaration_docs(attrs: &[syn::Attribute], indent: &str) -> String {
    let mut docs = String::new();
    for attr in attrs {
        if attr.path().is_ident("doc")
            && let syn::Meta::NameValue(v) = &attr.meta
            && let syn::Expr::Lit(lit) = &v.value
            && let syn::Lit::Str(s) = &lit.lit
        {
            let value = s.value();
            for line in value.split('\n') {
                docs.push_str(indent);
                docs.push_str("/// ");
                docs.push_str(line.strip_prefix(' ').unwrap_or(line).trim_end());
                docs.push('\n');
            }
        }
    }
    docs
}

fn function(
    sig: &Signature,
    vis: &syn::Visibility,
    trailing: bool,
    attrs: &[syn::Attribute],
) -> syn::Result<Tokens> {
    let docs = declaration_docs(attrs, "");
    let Params {
        args,
        ret,
        names,
        defaults,
    } = params(sig, false, true)?;
    let name = &sig.ident;
    let write = write_output(&ret);
    let n = args.len();
    let indices = 0..n;
    let call = quote!(super::#name(#(<#args as ::tyle::Read>::read(::tyle::Input::new(&module,heap,args[#indices]))?),*));
    let (marker, grant) = if sig.asyncness.is_some() {
        (
            "#[suspend] ",
            quote! {
                runtime.grant_suspend(stringify!(#name),&params,out,cost,move |heap,args,_|{
                    let future=#call;
                    Ok(module.host_future(future))
                });
            },
        )
    } else {
        (
            if trailing { "#[trailing] " } else { "" },
            quote! {
                runtime.grant(stringify!(#name),&params,out,cost,move |heap,args|{
                    let result=#call;
                    #write
                });
            },
        )
    };
    Ok(quote! {
        #vis mod #name {
            #[allow(unused_imports)]
            use super::*;
            pub fn binding(cost:u64)->::tyle::Binding{
                ::tyle::Binding::new(declaration(), |types|{
                    #(types.add::<#args>();)*
                    types.add::<#ret>();
                },move |module,runtime| grant(module,runtime,cost))
            }
            pub fn declaration()->String{
                let (args,_)=::tyle::export_params(&[#((#names,<#args as ::tyle::Tyle>::name(),#defaults)),*],false);
                format!("{}{}import fn {}({})->{};",#docs,#marker,stringify!(#name),args,<#ret as ::tyle::Tyle>::name())
            }
            pub fn grant(module:&::tyle::Module,runtime:&mut ::tyle::Runtime,cost:u64)->::std::result::Result<(),::tyle::Trap>{
                let module=module.clone();
                let params=[#(<#args as ::tyle::Tyle>::ty(module.registry())?),*];
                let out=<#ret as ::tyle::Tyle>::ty(module.registry())?;
                runtime.bind_registry(module.registry())?;
                #grant
                Ok(())
            }
        }
    })
}
fn interface(item: &syn::ItemTrait) -> syn::Result<Tokens> {
    let name = &item.ident;
    let vis = &item.vis;
    if !item.generics.params.is_empty() || item.supertraits.iter().any(|bound| !matches!(bound,syn::TypeParamBound::Trait(t) if t.path.is_ident("Send")||t.path.is_ident("Sync"))) {
        return Err(syn::Error::new_spanned(
            name,
            "only concrete traits with optional Send and Sync bounds are supported",
        ));
    }
    let binding = format_ident!("{}Binding", name);
    let docs = declaration_docs(&item.attrs, "");
    let marker = format!("Rust{name}");
    let adapter = format!("{name}Adapter");
    let mut methods = vec![];
    let mut grants = vec![];
    let mut dependencies = vec![];
    for member in &item.items {
        let TraitItem::Fn(f) = member else {
            return Err(syn::Error::new_spanned(member, "only methods can be bound"));
        };
        let Params {
            args,
            ret,
            names,
            defaults,
        } = params(&f.sig, true, false)?;
        dependencies.push(quote! {
            #(types.add::<#args>();)*
            types.add::<#ret>();
        });
        let method = &f.sig.ident;
        let method_docs = declaration_docs(&f.attrs, "");
        let import = format!("host_{name}_{method}");
        let indices = 1..=args.len();
        let write = write_output(&ret);
        methods.push(quote!{
            let (params,inputs)=::tyle::export_params(&[#((#names,<#args as ::tyle::Tyle>::name(),#defaults)),*],true);
            let ret=<#ret as ::tyle::Tyle>::name();
            api.push_str(#method_docs);
            api.push_str(&format!("fn {}({})->{};", stringify!(#method),params.trim_start_matches(','),ret));
            imports.push_str(&format!("import fn {}(host_receiver:{}{})->{};",#import,#marker,params,ret));
            body.push_str(&format!("fn {}(self{})->{} {{ return {}(self.handle{}); }}",stringify!(#method),params,ret,#import,inputs));
        });
        grants.push(quote!{{
            let module=module.clone();
            let params=[binding.ty(),#(<#args as ::tyle::Tyle>::ty(module.registry())?),*];
            let out=<#ret as ::tyle::Tyle>::ty(module.registry())?;
            runtime.grant(#import,&params,out,cost,move |heap,args|{
                let receiver=binding.get(heap,args[0])?;
                let result=receiver.#method(#(<#args as ::tyle::Read>::read(::tyle::Input::new(&module,heap,args[#indices]))?),*);
                 #write
            });
        }});
    }
    Ok(quote! {
        #[derive(Clone)]
        #vis struct #binding(::std::sync::Arc<Box<dyn #name+Send+Sync>>);
        impl #binding{
            pub fn new(value:impl #name+Send+Sync+'static)->Self{
                Self(::std::sync::Arc::new(Box::new(value)))
            }
            pub fn binding(cost:u64)->::tyle::Binding{
                ::tyle::Binding::new(Self::declaration(), |types|{#(#dependencies)*},
                    move |module,runtime| Self::grant(module,runtime,cost).map(|_|()))
            }
            pub fn declaration()->String{
                let mut api=String::new();
                let mut imports=String::new();
                let mut body=String::new();
                #(#methods)*
                format!("opaque {}; {} {}interface {} {{ {} }} struct {} {{handle:{}}} impl {} {{ {} }}",#marker,imports,#docs,stringify!(#name),api,#adapter,#marker,#adapter,body)
            }
            pub fn grant(module:&::tyle::Module,runtime:&mut ::tyle::Runtime,cost:u64)->::std::result::Result<::tyle::vm::HostPtr<Box<dyn #name+Send+Sync>>,::tyle::Trap>{
                let binding=::tyle::vm::HostPtr::<Box<dyn #name+Send+Sync>>::bind(module.registry(),#marker)?;
                runtime.bind_registry(module.registry())?;
                #(#grants)*
                Ok(binding)
            }
        }
        impl ::tyle::Tyle for #binding {
            fn name()->String{#adapter.into()}
            fn ty(types:&::tyle::Registry)->::std::result::Result<::tyle::Type,::tyle::Trap>{
                let bad=::tyle::Trap::SignatureMismatch;
                let ty=types.lookup(#adapter).ok_or(bad)?;
                let ::tyle::Kind::Struct(record)=&types.descriptor(ty).ok_or(bad)?.kind else{return Err(bad)};
                let pointer=::tyle::vm::HostPtr::<Box<dyn #name+Send+Sync>>::bind(types,#marker)?;
                if !matches!(record.fields.as_slice(),[(name,t)] if name=="handle" && *t==pointer.ty()){
                    return Err(bad);
                }
                Ok(ty)
            }
            fn write(self,module:&::tyle::Module,heap:&mut ::tyle::Heap)->::std::result::Result<::tyle::Value,::tyle::Trap>{
                let types=module.registry();
                let ty=<Self as ::tyle::Tyle>::ty(types)?;
                let handle=::tyle::vm::HostPtr::bind(types,#marker)?.share(heap,self.0)?;
                heap.pack(types,ty,0,&[handle])
            }
        }
    })
}

fn opaque_methods(item: &syn::ItemImpl) -> syn::Result<Tokens> {
    if item.trait_.is_some()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
    {
        return Err(syn::Error::new_spanned(
            item,
            "expected a concrete inherent impl",
        ));
    }
    let ty = &item.self_ty;
    let mut declarations = vec![];
    let mut dependencies = vec![];
    let mut grants = vec![];
    let mut policies = vec![];
    for member in &item.items {
        let syn::ImplItem::Fn(f) = member else {
            continue;
        };
        if !matches!(f.vis, syn::Visibility::Public(_)) {
            continue;
        }
        let Params {
            args,
            ret,
            names,
            defaults,
        } = params(&f.sig, true, true)?;
        let method = &f.sig.ident;
        let name = method.to_string().trim_start_matches("r#").to_owned();
        let cfg: Vec<_> = f
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("cfg"))
            .collect();
        let docs = declaration_docs(&f.attrs, "    ");
        let mut cost = None;
        for attr in f.attrs.iter().filter(|a| a.path().is_ident("tyle")) {
            attr.parse_nested_meta(|m| {
                if !m.path.is_ident("cost") || cost.is_some() {
                    return Err(m.error("expected one cost = integer"));
                }
                cost = Some(m.value()?.parse::<syn::LitInt>()?.base10_parse::<u64>()?);
                Ok(())
            })?;
        }
        let fallback = cost.map_or_else(|| quote!(default_cost), |n| quote!(#n));
        let enabled = format_ident!("__tyle_method_{}", policies.len());
        policies.push(quote!(#(#cfg)* let #enabled=policy(#name,#fallback);));
        let indices = 1..=args.len();
        let write = write_output(&ret);
        let (marker, grant) = if f.sig.asyncness.is_some() {
            let fields = (0..args.len()).map(syn::Index::from);
            (
                "#[suspend] ",
                quote! {
                    runtime.grant_suspend(&key,&params,out,cost,move |heap,args,_| {
                        let receiver=binding.shared(heap,args[0])?;
                        let inputs=(#(<#args as ::tyle::Read>::read(::tyle::Input::new(&module,heap,args[#indices]))?,)*);
                        Ok(module.host_future(async move {
                            let _ = &inputs;
                            Self::#method(&receiver,#(inputs.#fields),*).await
                        }))
                    });
                },
            )
        } else {
            (
                "",
                quote! {
                    runtime.grant(&key,&params,out,cost,move |heap,args| {
                        let receiver = binding.shared_ref(heap,args[0])?;
                        let result = Self::#method(receiver, #(<#args as ::tyle::Read>::read(::tyle::Input::new(&module,heap,args[#indices]))?),*);
                        #write
                    });
                },
            )
        };
        declarations.push(quote! {
            #(#cfg)* if #enabled.is_some() {
                let (params,_) = ::tyle::export_params(&[#((#names,<#args as ::tyle::Tyle>::name(),#defaults)),*],true);
                text.push_str(#docs);
                text.push_str(&format!("    {}import fn {}(self{}) -> {};\n",#marker,#name,params,<#ret as ::tyle::Tyle>::name()));
            }
        });
        dependencies.push(quote! {
            #(#cfg)* if #enabled.is_some() {
                #(types.add::<#args>();)*
                types.add::<#ret>();
            }
        });
        grants.push(quote! {
            #(#cfg)* if let Some(cost)=#enabled {
                let module = module.clone();
                let params = [binding.ty(), #(<#args as ::tyle::Tyle>::ty(module.registry())?),*];
                let out = <#ret as ::tyle::Tyle>::ty(module.registry())?;
                let key = format!("{}.{}",<Self as ::tyle::Opaque>::NAME,#name);
                #grant
            }
        });
    }
    if grants.is_empty() {
        return Err(syn::Error::new_spanned(
            item,
            "expected at least one pub fn method with &self",
        ));
    }
    Ok(quote! {
        impl #ty {
            pub fn tyle_methods() -> String {
                Self::binding(0).declaration().to_owned()
            }
            pub fn binding(cost:u64) -> ::tyle::Binding {
                Self::binding_with(cost,|_,c|Some(c))
            }
            pub fn binding_with(default_cost:u64,mut policy:impl FnMut(&str,u64)->Option<u64>) -> ::tyle::Binding {
                #(#policies)*
                let mut text = format!("impl {} {{\n",<Self as ::tyle::Opaque>::NAME);
                #(#declarations)*
                text.push('}');
                ::tyle::Binding::new(text, move |types| {
                    types.add::<::std::sync::Arc<Self>>();
                    #(#dependencies)*
                }, move |module,runtime| {
                    runtime.bind_registry(module.registry())?;
                    let binding = ::tyle::vm::HostPtr::<Self>::bind(module.registry(),<Self as ::tyle::Opaque>::NAME)?;
                    #(#grants)*
                    Ok(())
                })
            }
        }
    })
}

/// Turn a trait-shaped list of public Tyle functions into an owned Rust caller.
/// Bind once with `Api::new(&module)`. Each synchronous method returns
/// `Result<ReturnType, tyle::Failure>` and uses a fresh VM without host grants.
/// Defaults are 32 frames and 50,000 fuel. Override on the group or method.
///
/// ```ignore
/// #[tyle::import(depth = 16)]
/// pub trait Api {
///     #[tyle(fuel = 500)]
///     fn add(a: i64, b: i64) -> i64;
/// }
/// ```
#[proc_macro_attribute]
pub fn import(attr: TokenStream, input: TokenStream) -> TokenStream {
    imports::expand(attr.into(), parse_macro_input!(input as syn::ItemTrait))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

mod model;

/// Generate a view snapshot and deferred descriptors for explicitly marked methods.
#[proc_macro_attribute]
pub fn model(attr: TokenStream, input: TokenStream) -> TokenStream {
    let mut adapter = None;
    let parser = syn::meta::parser(|meta| {
        if !meta.path.is_ident("adapter") || adapter.is_some() {
            return Err(meta.error("expected adapter = path"));
        }
        adapter = Some(meta.value()?.parse::<syn::Path>()?);
        Ok(())
    });
    parse_macro_input!(attr with parser);
    model::expand(parse_macro_input!(input as syn::ItemImpl), adapter)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
