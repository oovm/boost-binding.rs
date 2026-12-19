//! `binding-node` 的编译期映射宏。

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{
    Attribute, FnArg, Ident, ImplItem, Item, ItemFn, ItemImpl, ItemStruct, LitStr, Meta, Pat, ReturnType, Token, Type,
    parse_macro_input, punctuated::Punctuated,
};

#[derive(Default)]
struct NapiArgs {
    object: bool,
    factory: bool,
    js_name: Option<String>,
}

impl Parse for NapiArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut args = NapiArgs::default();
        let metas = Punctuated::<Meta, Token![,]>::parse_terminated(input)?;
        for meta in metas {
            match meta {
                Meta::Path(path) if path.is_ident("object") => args.object = true,
                Meta::Path(path) if path.is_ident("factory") => args.factory = true,
                Meta::NameValue(pair) if pair.path.is_ident("js_name") => {
                    if let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) = pair.value {
                        args.js_name = Some(text.value());
                    } else {
                        return Err(syn::Error::new_spanned(pair, "js_name must be a string literal"));
                    }
                }
                other => return Err(syn::Error::new_spanned(other, "unsupported napi attribute argument")),
            }
        }
        Ok(args)
    }
}

fn snake_to_camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper_next = false;
    for ch in name.chars() {
        if ch == '_' {
            upper_next = true;
            continue;
        }
        if upper_next {
            out.extend(ch.to_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn upper_ident(parts: &[&str]) -> Ident {
    let joined = parts.join("_").to_uppercase();
    Ident::new(&joined, Span::call_site())
}

fn callback_ident(parts: &[&str]) -> Ident {
    let name = format!("__vmz_napi_{}", parts.join("_"));
    Ident::new(&name, Span::call_site())
}

/// 把 Rust 返回类型拆成 `(成功类型, 是否 Result)`。
fn split_result(output: &ReturnType) -> (Type, bool) {
    match output {
        ReturnType::Default => (syn::parse_quote!(()), false),
        ReturnType::Type(_, ty) => split_type_result(ty),
    }
}

fn split_type_result(ty: &Type) -> (Type, bool) {
    if let Type::Path(path) = ty {
        if let Some(last) = path.path.segments.last() {
            if last.ident == "Result" {
                if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                        return (inner.clone(), true);
                    }
                    return (syn::parse_quote!(()), true);
                }
            }
        }
    }
    (ty.clone(), false)
}

fn call_arguments(inputs: &Punctuated<FnArg, Token![,]>) -> syn::Result<Vec<(Ident, Type)>> {
    let mut out = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let FnArg::Typed(typed) = input else { continue };
        let ident = match typed.pat.as_ref() {
            Pat::Ident(pat) => pat.ident.clone(),
            _ => Ident::new(&format!("arg_{index}"), Span::call_site()),
        };
        out.push((ident, typed.ty.as_ref().clone()));
    }
    Ok(out)
}

fn parse_arguments(inputs: &Punctuated<FnArg, Token![,]>) -> (Vec<Ident>, Vec<Type>) {
    let pairs = call_arguments(inputs).unwrap_or_default();
    pairs.into_iter().unzip()
}

fn emit_function_callback(name: &Ident, func: &ItemFn, js_name: &str, is_async: bool) -> syn::Result<proc_macro2::TokenStream> {
    if is_async {
        return Err(syn::Error::new_spanned(func, "async napi functions are not supported by binding-node"));
    }
    let fn_name = &func.sig.ident;
    let inputs = &func.sig.inputs;
    let (arg_names, arg_types) = parse_arguments(inputs);
    let arg_count = arg_names.len();
    let (inner_ty, is_result) = split_result(&func.sig.output);
    let cb_ident = callback_ident(&["cb", &fn_name.to_string()]);
    let ctor_ident = callback_ident(&["register", &fn_name.to_string()]);
    let static_ident = upper_ident(&["__VMZ_NAPI_CTOR", &fn_name.to_string()]);
    let parse_args = arg_names.iter().zip(arg_types.iter()).enumerate().map(|(index, (name, ty))| {
        let index = syn::Index::from(index);
        quote! {
            let #name: #ty = <#ty as ::binding_node::FromNapi>::from_napi(env, args[#index])?;
        }
    });
    let call = quote! { #fn_name(#(#arg_names),*) };
    let call_expr = if is_result { call } else { quote! { ::std::result::Result::<#inner_ty, ::binding_node::Error>::Ok(#call) } };
    let generated_name = js_name.to_string();
    let _ = name;
    Ok(quote! {
        #[doc(hidden)]
        unsafe extern "C" fn #cb_ident(
            env_raw: ::binding_node::__private::raw::napi_env,
            info: ::binding_node::__private::raw::napi_callback_info,
        ) -> ::binding_node::__private::raw::napi_value {
            let env = ::binding_node::Env::from_raw(env_raw);
            let outcome = ::binding_node::__private::catch_unwind(::binding_node::__private::AssertUnwindSafe(
                || -> ::binding_node::Result<#inner_ty> {
                    let (args, _this) = unsafe { ::binding_node::__private::callback_args(env, info, #arg_count) }?;
                    #(#parse_args)*
                    #call_expr
                },
            ));
            let outcome = match outcome {
                Ok(result) => result,
                Err(_) => ::std::result::Result::Err(::binding_node::Error::from_reason("native callback panicked")),
            };
            unsafe { ::binding_node::__private::finish::<#inner_ty>(env, outcome) }
        }

        #[doc(hidden)]
        unsafe extern "C" fn #ctor_ident() {
            ::binding_node::__private::register_function(#generated_name, ::std::option::Option::Some(#cb_ident));
        }
        ::binding_node::__binding_node_ctor!(#static_ident = #ctor_ident);
    })
}

fn expand_object_struct(item: &ItemStruct) -> syn::Result<proc_macro2::TokenStream> {
    let name = &item.ident;
    let fields = match &item.fields {
        syn::Fields::Named(named) => &named.named,
        _ => return Err(syn::Error::new_spanned(item, "#[napi(object)] requires a struct with named fields")),
    };
    let mut from_fields = Vec::new();
    let mut to_fields = Vec::new();
    let mut ctor_fields = Vec::new();
    for field in fields {
        let ident = field.ident.as_ref().expect("named field");
        let ty = &field.ty;
        let js_name = snake_to_camel(&ident.to_string());
        from_fields.push(quote! {
            let #ident: #ty = {
                let raw_value = ::binding_node::__private::get_named_property(env, value, #js_name)?;
                <#ty as ::binding_node::FromNapi>::from_napi(env, raw_value)?
            };
        });
        to_fields.push(quote! {
            {
                let field_value = <#ty as ::binding_node::ToNapi>::to_napi(&self.#ident, env)?;
                ::binding_node::__private::set_named_property(env, object, #js_name, field_value)?;
            }
        });
        ctor_fields.push(quote! { #ident });
    }
    Ok(quote! {
        impl ::binding_node::FromNapi for #name {
            fn from_napi(env: ::binding_node::Env, value: ::binding_node::Value) -> ::binding_node::Result<Self> {
                #(#from_fields)*
                ::std::result::Result::Ok(Self { #(#ctor_fields),* })
            }
        }

        impl ::binding_node::ToNapi for #name {
            fn to_napi(&self, env: ::binding_node::Env) -> ::binding_node::Result<::binding_node::Value> {
                let object = ::binding_node::__private::new_object(env)?;
                #(#to_fields)*
                ::std::result::Result::Ok(object)
            }
        }
    })
}

fn expand_class_struct(item: &ItemStruct) -> syn::Result<proc_macro2::TokenStream> {
    let name = &item.ident;
    let class_name = name.to_string();
    let ctor_ident = callback_ident(&["register_class", &class_name]);
    let static_ident = upper_ident(&["__VMZ_NAPI_CTOR_CLASS", &class_name]);
    Ok(quote! {
        #[doc(hidden)]
        unsafe extern "C" fn #ctor_ident() {
            ::binding_node::__private::register_class(#class_name, ::std::option::Option::None);
        }
        ::binding_node::__binding_node_ctor!(#static_ident = #ctor_ident);
    })
}

struct MethodSpec {
    func: syn::ImplItemFn,
    args: NapiArgs,
}

fn expand_impl(mut item: ItemImpl) -> syn::Result<proc_macro2::TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new_spanned(&item, "#[napi] cannot be placed on a trait impl"));
    }
    let self_ty = match item.self_ty.as_ref() {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.clone())
            .ok_or_else(|| syn::Error::new_spanned(&item.self_ty, "unsupported impl type"))?,
        other => return Err(syn::Error::new_spanned(other, "unsupported impl type")),
    };
    let class_name = self_ty.to_string();
    let mut specs = Vec::new();
    for entry in &mut item.items {
        let ImplItem::Fn(func) = entry else { continue };
        let napi_attrs: Vec<Attribute> = func
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("napi"))
            .cloned()
            .collect();
        if napi_attrs.is_empty() {
            continue;
        }
        func.attrs.retain(|attr| !attr.path().is_ident("napi"));
        let mut parsed = NapiArgs::default();
        if let Some(attr) = napi_attrs.first() {
            match &attr.meta {
                Meta::Path(_) => {}
                Meta::List(_) => {
                    parsed = attr.parse_args_with(|input: ParseStream| NapiArgs::parse(input))?;
                }
                other => return Err(syn::Error::new_spanned(other, "unsupported napi attribute")),
            }
        }
        specs.push(MethodSpec { func: func.clone(), args: parsed });
    }

    let mut generated = Vec::new();
    for spec in specs {
        let method_name = &spec.func.sig.ident;
        let method_string = method_name.to_string();
        let has_receiver = spec.func.sig.inputs.iter().any(|input| matches!(input, FnArg::Receiver(_)));
        let is_mut_receiver = spec.func.sig.inputs.iter().any(|input| match input {
            FnArg::Receiver(receiver) => receiver.mutability.is_some(),
            _ => false,
        });
        let (arg_names, arg_types) = parse_arguments(&spec.func.sig.inputs);
        let arg_count = arg_names.len();
        let (inner_ty, is_result) = split_result(&spec.func.sig.output);
        let parse_args = arg_names.iter().zip(arg_types.iter()).enumerate().map(|(index, (name, ty))| {
            let index = syn::Index::from(index);
            quote! {
                let #name: #ty = <#ty as ::binding_node::FromNapi>::from_napi(env, args[#index])?;
            }
        });

        if spec.args.factory {
            if has_receiver {
                return Err(syn::Error::new_spanned(&spec.func, "factory method must not take self"));
            }
            let js_name = spec.args.js_name.clone().unwrap_or_else(|| snake_to_camel(&method_string));
            let ctor_cb = callback_ident(&["ctor", &class_name, &method_string]);
            let static_cb = callback_ident(&["static", &class_name, &method_string]);
            let register_cb = callback_ident(&["register_factory", &class_name, &method_string]);
            let static_ident = upper_ident(&["__VMZ_NAPI_CTOR_FACTORY", &class_name, &method_string]);
            let call = quote! { #self_ty::#method_name(#(#arg_names),*) };
            let construct = if is_result {
                call
            } else {
                quote! { ::std::result::Result::<#self_ty, ::binding_node::Error>::Ok(#call) }
            };
            generated.push(quote! {
                #[doc(hidden)]
                unsafe extern "C" fn #ctor_cb(
                    env_raw: ::binding_node::__private::raw::napi_env,
                    info: ::binding_node::__private::raw::napi_callback_info,
                ) -> ::binding_node::__private::raw::napi_value {
                    let env = ::binding_node::Env::from_raw(env_raw);
                    let outcome = ::binding_node::__private::catch_unwind(::binding_node::__private::AssertUnwindSafe(
                        || -> ::binding_node::Result<::binding_node::Value> {
                            let (args, this) = unsafe { ::binding_node::__private::callback_args(env, info, #arg_count) }?;
                            #(#parse_args)*
                            let instance: #self_ty = #construct?;
                            unsafe { ::binding_node::__private::wrap_native(env, this, ::std::boxed::Box::new(instance))? };
                            ::std::result::Result::Ok(this)
                        },
                    ));
                    let outcome = match outcome {
                        Ok(result) => result,
                        Err(_) => ::std::result::Result::Err(::binding_node::Error::from_reason("native constructor panicked")),
                    };
                    unsafe { ::binding_node::__private::finish::<::binding_node::Value>(env, outcome) }
                }

                #[doc(hidden)]
                unsafe extern "C" fn #static_cb(
                    env_raw: ::binding_node::__private::raw::napi_env,
                    info: ::binding_node::__private::raw::napi_callback_info,
                ) -> ::binding_node::__private::raw::napi_value {
                    let env = ::binding_node::Env::from_raw(env_raw);
                    let outcome = ::binding_node::__private::catch_unwind(::binding_node::__private::AssertUnwindSafe(
                        || -> ::binding_node::Result<::binding_node::Value> {
                            let (args, this) = unsafe { ::binding_node::__private::callback_args(env, info, #arg_count) }?;
                            unsafe { ::binding_node::__private::construct_with_this(env, this, &args) }
                        },
                    ));
                    let outcome = match outcome {
                        Ok(result) => result,
                        Err(_) => ::std::result::Result::Err(::binding_node::Error::from_reason("native factory panicked")),
                    };
                    unsafe { ::binding_node::__private::finish::<::binding_node::Value>(env, outcome) }
                }

                #[doc(hidden)]
                unsafe extern "C" fn #register_cb() {
                    ::binding_node::__private::register_class(#class_name, ::std::option::Option::Some(#ctor_cb));
                    ::binding_node::__private::register_method(
                        #class_name,
                        ::binding_node::__private::MethodEntry {
                            name: #js_name,
                            callback: ::std::option::Option::Some(#static_cb),
                            is_static: true,
                        },
                    );
                }
                ::binding_node::__binding_node_ctor!(#static_ident = #register_cb);
            });
            continue;
        }

        if !has_receiver {
            return Err(syn::Error::new_spanned(&spec.func, "class methods without self must use #[napi(factory)]"));
        }
        let js_name = spec.args.js_name.clone().unwrap_or_else(|| snake_to_camel(&method_string));
        let cb_ident = callback_ident(&["method", &class_name, &method_string]);
        let register_cb = callback_ident(&["register_method", &class_name, &method_string]);
        let static_ident = upper_ident(&["__VMZ_NAPI_CTOR_METHOD", &class_name, &method_string]);
        let receiver = if is_mut_receiver {
            quote! { let receiver = &mut *receiver_ptr; }
        } else {
            quote! { let receiver = &*receiver_ptr; }
        };
        let call = quote! { #self_ty::#method_name(receiver, #(#arg_names),*) };
        let call_expr = if is_result { call } else { quote! { ::std::result::Result::<#inner_ty, ::binding_node::Error>::Ok(#call) } };
        generated.push(quote! {
            #[doc(hidden)]
            unsafe extern "C" fn #cb_ident(
                env_raw: ::binding_node::__private::raw::napi_env,
                info: ::binding_node::__private::raw::napi_callback_info,
            ) -> ::binding_node::__private::raw::napi_value {
                let env = ::binding_node::Env::from_raw(env_raw);
                let outcome = ::binding_node::__private::catch_unwind(::binding_node::__private::AssertUnwindSafe(
                    || -> ::binding_node::Result<#inner_ty> {
                        let (args, this) = unsafe { ::binding_node::__private::callback_args(env, info, #arg_count) }?;
                        let receiver_ptr = unsafe { ::binding_node::__private::unwrap_native::<#self_ty>(env, this) }?;
                        #receiver
                        #(#parse_args)*
                        #call_expr
                    },
                ));
                let outcome = match outcome {
                    Ok(result) => result,
                    Err(_) => ::std::result::Result::Err(::binding_node::Error::from_reason("native method panicked")),
                };
                unsafe { ::binding_node::__private::finish::<#inner_ty>(env, outcome) }
            }

            #[doc(hidden)]
            unsafe extern "C" fn #register_cb() {
                ::binding_node::__private::register_method(
                    #class_name,
                    ::binding_node::__private::MethodEntry {
                        name: #js_name,
                        callback: ::std::option::Option::Some(#cb_ident),
                        is_static: false,
                    },
                );
            }
            ::binding_node::__binding_node_ctor!(#static_ident = #register_cb);
        });
    }

    let mut tokens = quote! { #item };
    for block in generated {
        tokens.extend(block);
    }
    Ok(tokens)
}

fn expand(args: NapiArgs, item: proc_macro2::TokenStream) -> syn::Result<proc_macro2::TokenStream> {
    let parsed: Item = syn::parse2(item)?;
    match parsed {
        Item::Struct(item) => {
            let mut out = quote! { #item };
            if args.object {
                out.extend(expand_object_struct(&item)?);
            } else {
                out.extend(expand_class_struct(&item)?);
            }
            Ok(out)
        }
        Item::Fn(item) => {
            let js_name = args.js_name.unwrap_or_else(|| snake_to_camel(&item.sig.ident.to_string()));
            let is_async = item.sig.asyncness.is_some();
            let generated = emit_function_callback(&item.sig.ident, &item, &js_name, is_async)?;
            let mut out = quote! { #item };
            out.extend(generated);
            Ok(out)
        }
        Item::Impl(item) => expand_impl(item),
        other => Err(syn::Error::new_spanned(other, "unsupported item for #[napi]")),
    }
}

/// 把加注操作映射展开为 Node-API 回调与注册描述符。
#[proc_macro_attribute]
pub fn napi(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as NapiArgs);
    match expand(args, item.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[allow(dead_code)]
fn _use_lit_str(_: LitStr) {}
