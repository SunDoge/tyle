use proc_macro2::TokenStream;
use quote::quote;
use syn::{Error, FnArg, ItemTrait, LitInt, TraitItem, ext::IdentExt, parse::Parser};

#[derive(Default)]
struct Limits {
    depth: Option<usize>,
    fuel: Option<u64>,
}

impl Limits {
    fn parse(&mut self, meta: syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
        if meta.path.is_ident("depth") && self.depth.is_none() {
            let value = meta.value()?.parse::<LitInt>()?.base10_parse()?;
            if value == 0 {
                return Err(meta.error("depth must be positive"));
            }
            self.depth = Some(value);
        } else if meta.path.is_ident("fuel") && self.fuel.is_none() {
            self.fuel = Some(meta.value()?.parse::<LitInt>()?.base10_parse()?);
        } else {
            return Err(meta.error("expected a single depth or fuel limit"));
        }
        Ok(())
    }
}

pub fn expand(attr: TokenStream, item: ItemTrait) -> syn::Result<TokenStream> {
    let mut defaults = Limits::default();
    syn::meta::parser(|meta| defaults.parse(meta)).parse2(attr)?;
    if item.unsafety.is_some()
        || item.auto_token.is_some()
        || !item.supertraits.is_empty()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
        || item.items.is_empty()
    {
        return Err(Error::new_spanned(
            item,
            "expected a non-generic list of Tyle functions",
        ));
    }
    let name = item.ident;
    let vis = item.vis;
    let attrs = item.attrs;
    let mut fields = Vec::new();
    let mut bindings = Vec::new();
    let mut methods = Vec::new();
    let mut types = Vec::new();
    for member in item.items {
        let TraitItem::Fn(method) = member else {
            return Err(Error::new_spanned(
                member,
                "expected a Tyle function declaration",
            ));
        };
        let sig = &method.sig;
        if method.default.is_some()
            || sig.asyncness.is_some()
            || sig.constness.is_some()
            || sig.abi.is_some()
            || sig.generics.where_clause.is_some()
        {
            return Err(Error::new_spanned(
                method,
                "expected a synchronous Tyle function without a body",
            ));
        }
        let ident = &sig.ident;
        let entry = ident.unraw().to_string();
        if entry == "new" {
            return Err(Error::new_spanned(
                ident,
                "new is reserved for binding a module",
            ));
        }
        let mut limits = Limits::default();
        let mut docs = Vec::new();
        for attr in &method.attrs {
            if attr.path().is_ident("tyle") {
                attr.parse_nested_meta(|meta| limits.parse(meta))?;
            } else if attr.path().is_ident("doc") {
                docs.push(attr);
            } else {
                return Err(Error::new_spanned(
                    attr,
                    "expected #[tyle(depth = ..., fuel = ...)] or documentation",
                ));
            }
        }
        let depth = limits.depth.or(defaults.depth).unwrap_or(32);
        let fuel = limits.fuel.or(defaults.fuel).unwrap_or(50_000);
        let mut args = Vec::new();
        for input in &sig.inputs {
            let FnArg::Typed(arg) = input else {
                return Err(Error::new_spanned(input, "omit self on Tyle imports"));
            };
            let syn::Pat::Ident(pat) = &*arg.pat else {
                return Err(Error::new_spanned(input, "expected a named argument"));
            };
            if !arg.attrs.is_empty()
                || pat.by_ref.is_some()
                || pat.subpat.is_some()
                || pat.mutability.is_some()
            {
                return Err(Error::new_spanned(input, "expected a plain named argument"));
            }
            args.push(&pat.ident);
        }
        let super::Params {
            args: params, ret, ..
        } = super::params(sig, false, true)?;
        let tuple = quote!((#(#params,)*));
        fields.push(quote!(#ident: ::tyle::Imported<#tuple, #ret>));
        bindings.push(quote!(#ident: ::tyle::Imported::bind(module, #entry, #depth, #fuel)?));
        types.push(quote! {
            <#tuple as ::tyle::Arguments>::collect_types(types);
            types.add::<#ret>();
        });
        methods.push(quote! {
            #(#docs)*
            #vis fn #ident(&self, #(#args: #params),*) -> ::core::result::Result<#ret, ::tyle::Failure> {
                self.#ident.call((#(#args,)*))
            }
        });
    }
    Ok(quote! {
        #(#attrs)*
        #vis struct #name { #(#fields,)* }
        impl ::tyle::Imports for #name {
            fn collect_types(types: &mut ::tyle::Declarations) { #(#types)* }
        }
        impl #name {
            #vis fn new(module: &::tyle::Module) -> ::core::result::Result<Self, ::tyle::ImportError> {
                Ok(Self { #(#bindings,)* })
            }
            #(#methods)*
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn rejects_invalid_declarations() {
        for item in [
            parse_quote!(
                trait Api {
                    fn new();
                }
            ),
            parse_quote!(
                trait Api {
                    fn run(&self);
                }
            ),
            parse_quote!(
                trait Api {
                    async fn run();
                }
            ),
            parse_quote!(
                trait Api {
                    fn run() {}
                }
            ),
            parse_quote!(
                trait Api {
                    fn run<T>(x: T);
                }
            ),
            parse_quote!(
                trait Api {
                    #[tyle(depth = 0)]
                    fn run();
                }
            ),
            parse_quote!(
                trait Api {
                    #[tyle(fuel = 2, fuel = 3)]
                    fn run();
                }
            ),
        ] {
            assert!(expand(TokenStream::new(), item).is_err());
        }
    }
}
