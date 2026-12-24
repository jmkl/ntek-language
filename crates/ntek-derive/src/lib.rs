//! Derive macros for [`ntek::ToJsonValue`] / [`ntek::FromJsonValue`] /
//! [`ntek::IntoValue`]: convert between a Rust struct/enum and the
//! JSON-shaped subset of `ntek::Value` without hand-writing field-by-field
//! codecs, plus the `#[ntek_fn]` attribute registering host functions.
//!
//! ```ignore
//! #[derive(ntek::ToJsonValue, ntek::FromJsonValue)]
//! #[ntek(rename_all = "camelCase")]
//! pub struct PixelImage {
//!     pub width: u32,
//!     pub color_space: String, // wire name: "colorSpace"
//! }
//! ```
//!
//! Supported `#[ntek(...)]` attributes (a deliberately small subset):
//!
//! - container: `rename_all = "camelCase" | "PascalCase" | "snake_case" |
//!   "lowercase" | "SCREAMING_SNAKE_CASE"`, `tag = "kind"` (enums),
//!   `rename_all_fields = "..."` (tagged-enum variant fields)
//! - variant / field: `rename = "wireName"`
//! - field: `skip` (never encoded; decodes to `Default::default()`),
//!   `null` (an `Option` field encodes `None` as an explicit `null` key
//!   instead of being omitted),
//!   `default` (missing/`null` decodes to `Default::default()`),
//!   `default = "path::to::fn"` (missing/`null` decodes via the function)
//!
//! Encoding rules: struct fields become object keys; `Option<T>` fields are
//! omitted when `None`. Decoding rules: required fields must be present,
//! `Option<T>` fields are `None` when missing or `null`. Unit enums encode
//! as their variant name (after renaming) as a string; with `tag`, enums
//! encode as `{ "<tag>": "<variant>", ...fields }` and decode by that key.

extern crate proc_macro;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, quote};
use syn::{
    Attribute, Data, DeriveInput, Expr, ExprLit, Fields, FnArg, Generics, Ident, ItemFn, Lit, Meta,
    MetaNameValue, Pat, ReturnType, Token, Type, Variant, parse_macro_input,
    punctuated::Punctuated, spanned::Spanned,
};

#[proc_macro_derive(ToJsonValue, attributes(ntek))]
pub fn derive_to_json_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input, Kind::To)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

#[proc_macro_derive(FromJsonValue, attributes(ntek))]
pub fn derive_from_json_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input, Kind::From)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

/// `#[derive(IntoValue)]`: implement the host-boundary conversion from
/// `ToJsonValue` (`into_value` is `to_json_value`). Derive both:
///
/// ```ignore
/// #[derive(ntek::ToJsonValue, ntek::IntoValue)]
/// struct Reply { ok: bool }
/// ```
#[proc_macro_derive(IntoValue)]
pub fn derive_into_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = &input.ident;
    let mut generics = input.generics.clone();
    let params: Vec<Ident> = generics.type_params().map(|tp| tp.ident.clone()).collect();
    for ident in params {
        generics
            .make_where_clause()
            .predicates
            .push(syn::parse_quote!(#ident: ::ntek::ToJsonValue));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    quote! {
        impl #impl_generics ::ntek::IntoValue for #name #ty_generics #where_clause {
            fn into_value(self) -> ::ntek::Value {
                ::ntek::ToJsonValue::to_json_value(&self)
            }
        }
    }
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    To,
    From,
}

impl Kind {
    fn trait_name(self) -> Ident {
        match self {
            Kind::To => syn::parse_str("ToJsonValue").unwrap(),
            Kind::From => syn::parse_str("FromJsonValue").unwrap(),
        }
    }
    fn trait_bound(self) -> syn::TypeParamBound {
        match self {
            Kind::To => syn::parse_quote!(::ntek::ToJsonValue),
            Kind::From => syn::parse_quote!(::ntek::FromJsonValue),
        }
    }
}

// ---- attribute handling -----------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RenameRule {
    #[default]
    None,
    LowerCase,
    SnakeCase,
    CamelCase,
    PascalCase,
    ScreamingSnakeCase,
}

fn parse_rule(s: &str) -> syn::Result<RenameRule> {
    Ok(match s {
        "lowercase" => RenameRule::LowerCase,
        "snake_case" => RenameRule::SnakeCase,
        "camelCase" => RenameRule::CamelCase,
        "PascalCase" => RenameRule::PascalCase,
        "SCREAMING_SNAKE_CASE" => RenameRule::ScreamingSnakeCase,
        other => {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                format!("unknown ntek rename rule `{other}`"),
            ));
        }
    })
}

fn to_snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        match c {
            'A'..='Z' => {
                if i > 0 && !out.ends_with('_') {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            }
            _ => out.push(c),
        }
    }
    out
}

fn capitalize_head(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_ascii_uppercase().to_string() + chars.as_str(),
    }
}

fn apply_rule(rule: RenameRule, name: &str) -> String {
    match rule {
        RenameRule::None => name.to_string(),
        RenameRule::LowerCase => name.to_lowercase(),
        RenameRule::SnakeCase => to_snake(name),
        RenameRule::ScreamingSnakeCase => to_snake(name).to_uppercase(),
        RenameRule::CamelCase => {
            let snake = to_snake(name);
            let mut parts = snake.split('_');
            let first = parts.next().unwrap_or_default().to_string();
            first + &parts.map(capitalize_head).collect::<String>()
        }
        RenameRule::PascalCase => {
            let snake = to_snake(name);
            snake.split('_').map(capitalize_head).collect()
        }
    }
}

/// One `#[ntek(...)]` item: either a bare word (`skip`, `default`) or
/// `name = "value"` with a string value.
struct AttrItem {
    name: String,
    value: Option<String>,
    span: proc_macro2::Span,
}

fn ntek_items(attrs: &[Attribute]) -> syn::Result<Vec<AttrItem>> {
    let mut out = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("ntek") {
            continue;
        }
        let items = attr.parse_args_with(
            syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
        )?;
        for meta in items {
            match meta {
                Meta::Path(path) => out.push(AttrItem {
                    name: path.get_ident().map(|i| i.to_string()).unwrap_or_default(),
                    value: None,
                    span: path.span(),
                }),
                Meta::NameValue(nv) => {
                    let value = match &nv.value {
                        Expr::Lit(expr_lit) => match &expr_lit.lit {
                            Lit::Str(s) => Some(s.value()),
                            _ => None,
                        },
                        _ => None,
                    };
                    let Some(value) = value else {
                        return Err(syn::Error::new(
                            nv.value.span(),
                            "ntek attribute values must be string literals",
                        ));
                    };
                    out.push(AttrItem {
                        name: nv
                            .path
                            .get_ident()
                            .map(|i| i.to_string())
                            .unwrap_or_default(),
                        value: Some(value),
                        span: nv.path.span(),
                    });
                }
                Meta::List(list) => {
                    return Err(syn::Error::new(list.span(), "unknown ntek attribute"));
                }
            }
        }
    }
    Ok(out)
}

#[derive(Default)]
struct ContainerAttrs {
    rename_all: RenameRule,
    rename_all_fields: Option<RenameRule>,
    tag: Option<String>,
}

fn container_attrs(attrs: &[Attribute]) -> syn::Result<ContainerAttrs> {
    let items = ntek_items(attrs)?;
    let mut out = ContainerAttrs::default();
    for item in &items {
        match item.name.as_str() {
            "rename_all" => {
                out.rename_all = parse_rule(item.value.as_deref().unwrap_or_default())?;
            }
            "rename_all_fields" => {
                out.rename_all_fields =
                    Some(parse_rule(item.value.as_deref().unwrap_or_default())?);
            }
            "tag" => out.tag = item.value.clone(),
            other => {
                return Err(syn::Error::new(
                    item.span,
                    format!("unknown ntek container attribute `{other}`"),
                ));
            }
        }
    }
    Ok(out)
}

// ---- fields -----------------------------------------------------------------

#[derive(Clone)]
enum DefaultKind {
    Bare,
    Expr(Expr),
}

struct FieldInfo {
    ident: Option<Ident>,
    index: usize,
    ty: Type,
    wire: String,
    skip: bool,
    null: bool,
    default: Option<DefaultKind>,
    option_inner: Option<Type>,
}

fn option_inner(ty: &Type) -> Option<Type> {
    let Type::Path(tp) = ty else { return None };
    let segment = tp.path.segments.last()?;
    if segment.ident != "Option" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first() {
        Some(syn::GenericArgument::Type(inner)) => Some(inner.clone()),
        _ => None,
    }
}

fn field_infos(fields: &Fields, fields_rule: RenameRule) -> syn::Result<Vec<FieldInfo>> {
    let mut out = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let items = ntek_items(&field.attrs)?;
        let mut wire = match &field.ident {
            Some(ident) => apply_rule(fields_rule, &ident.to_string()),
            None => String::new(), // tuple fields are positional, not renamed
        };
        let mut skip = false;
        let mut null = false;
        let mut default = None;
        for item in &items {
            match item.name.as_str() {
                "rename" => {
                    wire = item.value.clone().unwrap_or_default();
                }
                "skip" => skip = true,
                "null" => null = true,
                "default" => match &item.value {
                    None => default = Some(DefaultKind::Bare),
                    Some(path) => {
                        let expr: Expr = syn::parse_str(path).map_err(|_| {
                            syn::Error::new(
                                item.span,
                                format!("`default = \"{path}\"` is not a valid expression"),
                            )
                        })?;
                        default = Some(DefaultKind::Expr(expr));
                    }
                },
                other => {
                    return Err(syn::Error::new(
                        item.span,
                        format!("unknown ntek field attribute `{other}`"),
                    ));
                }
            }
        }
        out.push(FieldInfo {
            ident: field.ident.clone(),
            index,
            option_inner: option_inner(&field.ty),
            ty: field.ty.clone(),
            wire,
            skip,
            null,
            default,
        });
    }
    Ok(out)
}

fn push_stmt(info: &FieldInfo, access: TokenStream2, enum_pairs: bool) -> TokenStream2 {
    // `access` is the field binding for enum variants; struct fields are
    // reached through `self.<ident>` instead.
    let wire = &info.wire;
    if info.skip {
        return quote!();
    }
    let ident = info.ident.as_ref().expect("push_stmt is for named fields");
    if info.null {
        if let Some(inner) = &info.option_inner {
            return if enum_pairs {
                quote! {
                    pairs.push((#wire, match #access {
                        ::core::option::Option::Some(inner) =>
                            <#inner as ::ntek::ToJsonValue>::to_json_value(inner),
                        ::core::option::Option::None => ::ntek::Value::Null,
                    }));
                }
            } else {
                quote! {
                    pairs.push((#wire, match &self.#ident {
                        ::core::option::Option::Some(inner) =>
                            <#inner as ::ntek::ToJsonValue>::to_json_value(inner),
                        ::core::option::Option::None => ::ntek::Value::Null,
                    }));
                }
            };
        }
    }
    if let Some(inner) = &info.option_inner {
        return if enum_pairs {
            quote! {
                if let ::core::option::Option::Some(inner) = #access {
                    pairs.push((#wire, <#inner as ::ntek::ToJsonValue>::to_json_value(inner)));
                }
            }
        } else {
            quote! {
                if let ::core::option::Option::Some(inner) = &self.#ident {
                    pairs.push((#wire, <#inner as ::ntek::ToJsonValue>::to_json_value(inner)));
                }
            }
        };
    }
    let ty = &info.ty;
    if enum_pairs {
        quote! { pairs.push((#wire, <#ty as ::ntek::ToJsonValue>::to_json_value(#access))); }
    } else {
        quote! { pairs.push((#wire, <#ty as ::ntek::ToJsonValue>::to_json_value(&self.#ident))); }
    }
}

/// Decode expression for one field from the object value bound to `v`.
fn decode_expr(info: &FieldInfo) -> TokenStream2 {
    let wire = &info.wire;
    let ty = &info.ty;
    if info.skip {
        return quote!(::core::default::Default::default());
    }
    if let Some(default) = &info.default {
        let missing = match default {
            DefaultKind::Bare => quote!(::core::default::Default::default()),
            DefaultKind::Expr(e) => quote!((#e)()),
        };
        return quote! {
            match v.opt_field(#wire) {
                ::core::option::Option::None => #missing,
                ::core::option::Option::Some(f) => <#ty as ::ntek::FromJsonValue>::from_json_value(f)
                    .map_err(|e| ::ntek::wrap_field_error(#wire, e))?,
            }
        };
    }
    if let Some(inner) = &info.option_inner {
        return quote! {
            match v.opt_field(#wire) {
                ::core::option::Option::None => ::core::option::Option::None,
                ::core::option::Option::Some(f) => ::core::option::Option::Some(
                    <#inner as ::ntek::FromJsonValue>::from_json_value(f)
                        .map_err(|e| ::ntek::wrap_field_error(#wire, e))?,
                ),
            }
        };
    }
    quote! {
        <#ty as ::ntek::FromJsonValue>::from_json_value(v.field(#wire)?)
            .map_err(|e| ::ntek::wrap_field_error(#wire, e))?
    }
}

// ---- expansion --------------------------------------------------------------

fn bounded_generics(input: &DeriveInput, kind: Kind) -> Generics {
    let mut generics = input.generics.clone();
    for tp in generics.type_params_mut() {
        tp.bounds.push(kind.trait_bound());
    }
    generics
}

fn expand(input: &DeriveInput, kind: Kind) -> syn::Result<TokenStream2> {
    let container = container_attrs(&input.attrs)?;
    let trait_ident = kind.trait_name();
    let generics = bounded_generics(input, kind);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let name = &input.ident;

    let body = match &input.data {
        Data::Struct(data) => expand_struct(data, &container, kind)?,
        Data::Enum(data) => expand_enum(data, &container, kind)?,
        Data::Union(_) => {
            return Err(syn::Error::new(
                name.span(),
                "ntek json-value derives do not support unions",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics ::ntek::#trait_ident for #name #ty_generics #where_clause {
            #body
        }
    })
}

fn expand_struct(
    data: &syn::DataStruct,
    container: &ContainerAttrs,
    kind: Kind,
) -> syn::Result<TokenStream2> {
    let infos = field_infos(&data.fields, container.rename_all)?;
    Ok(match kind {
        Kind::To => {
            let body = match &data.fields {
                Fields::Named(_) => {
                    let stmts: Vec<TokenStream2> = infos
                        .iter()
                        .map(|i| push_stmt(i, quote!(), false))
                        .collect();
                    quote! {
                        let mut pairs: ::std::vec::Vec<(&str, ::ntek::Value)> = ::std::vec::Vec::new();
                        #(#stmts)*
                        ::ntek::Value::json_object(pairs)
                    }
                }
                Fields::Unit => {
                    quote! { ::ntek::Value::json_object(::std::vec::Vec::<(&str, ::ntek::Value)>::new()) }
                }
                Fields::Unnamed(_) if infos.len() == 1 => {
                    let ty = &infos[0].ty;
                    quote! { <#ty as ::ntek::ToJsonValue>::to_json_value(&self.0) }
                }
                Fields::Unnamed(_) => {
                    let elems: Vec<TokenStream2> = infos
                        .iter()
                        .map(|i| {
                            let ty = &i.ty;
                            let idx = syn::Index::from(i.index);
                            quote!(<#ty as ::ntek::ToJsonValue>::to_json_value(&self.#idx))
                        })
                        .collect();
                    quote! { ::ntek::Value::Vec(::std::vec![#(#elems),*]) }
                }
            };
            quote! {
                fn to_json_value(&self) -> ::ntek::Value {
                    #body
                }
            }
        }
        Kind::From => {
            let body = match &data.fields {
                Fields::Named(_) => {
                    let assigns = infos.iter().map(|i| {
                        let ident = i.ident.as_ref().unwrap();
                        let expr = decode_expr(i);
                        quote!(#ident: #expr)
                    });
                    quote! {
                        Ok(Self { #(#assigns),* })
                    }
                }
                Fields::Unit => quote!(Ok(Self)),
                Fields::Unnamed(_) if infos.len() == 1 => {
                    let ty = &infos[0].ty;
                    quote! { <#ty as ::ntek::FromJsonValue>::from_json_value(v).map(Self) }
                }
                Fields::Unnamed(_) => {
                    let elems: Vec<TokenStream2> = infos
                        .iter()
                        .map(|i| {
                            let ty = &i.ty;
                            let idx = syn::Index::from(i.index);
                            quote! {
                                <#ty as ::ntek::FromJsonValue>::from_json_value(
                                    arr.get(#idx).ok_or_else(|| ::ntek::Error::host(
                                        ::std::string::ToString::to_string("missing array element")))?)
                            }
                        })
                        .collect();
                    quote! {
                        let arr = v.as_array().ok_or_else(|| ::ntek::Error::host(
                            ::std::format!("expected an array, got {}", v.type_of())))?;
                        Ok(Self(#(#elems),*))
                    }
                }
            };
            quote! {
                fn from_json_value(v: &::ntek::Value) -> ::ntek::Result<Self> {
                    #body
                }
            }
        }
    })
}

fn variant_wire(variant: &Variant, rule: RenameRule) -> syn::Result<String> {
    let items = ntek_items(&variant.attrs)?;
    for item in &items {
        match item.name.as_str() {
            "rename" => return Ok(item.value.clone().unwrap_or_default()),
            other => {
                return Err(syn::Error::new(
                    item.span,
                    format!("unknown ntek variant attribute `{other}`"),
                ));
            }
        }
    }
    Ok(apply_rule(rule, &variant.ident.to_string()))
}

fn variant_field_rule(variant: &Variant, container: &ContainerAttrs) -> syn::Result<RenameRule> {
    if let Some(rule) = container.rename_all_fields {
        return Ok(rule);
    }
    let items = ntek_items(&variant.attrs)?;
    for item in &items {
        if item.name == "rename_all" {
            return parse_rule(item.value.as_deref().unwrap_or_default());
        }
    }
    Ok(RenameRule::None)
}

fn expand_enum(
    data: &syn::DataEnum,
    container: &ContainerAttrs,
    kind: Kind,
) -> syn::Result<TokenStream2> {
    match (&container.tag, kind) {
        (Some(tag), Kind::To) => {
            let arms = data
                .variants
                .iter()
                .map(|variant| tagged_to_arm(variant, container, tag))
                .collect::<syn::Result<Vec<_>>>()?;
            Ok(quote! {
                fn to_json_value(&self) -> ::ntek::Value {
                    match self {
                        #(#arms)*
                    }
                }
            })
        }
        (Some(tag), Kind::From) => {
            let arms = data
                .variants
                .iter()
                .map(|variant| tagged_from_arm(variant, container, tag))
                .collect::<syn::Result<Vec<_>>>()?;
            Ok(quote! {
                fn from_json_value(v: &::ntek::Value) -> ::ntek::Result<Self> {
                    let tag = v.req_str(#tag)?;
                    match tag.as_str() {
                        #(#arms)*
                        other => Err(::ntek::Error::host(
                            ::std::format!("unknown variant `{other}`"))),
                    }
                }
            })
        }
        (None, Kind::To) => {
            let arms = data
                .variants
                .iter()
                .map(|variant| {
                    if !matches!(variant.fields, Fields::Unit) {
                        return Err(syn::Error::new(
                            variant.ident.span(),
                            "data-carrying enum variants need #[ntek(tag = \"...\")]",
                        ));
                    }
                    let ident = &variant.ident;
                    let wire = variant_wire(variant, container.rename_all)?;
                    Ok(quote! {
                        Self::#ident => ::ntek::Value::Str(::std::string::ToString::to_string(#wire).into()),
                    })
                })
                .collect::<syn::Result<Vec<_>>>()?;
            Ok(quote! {
                fn to_json_value(&self) -> ::ntek::Value {
                    match self {
                        #(#arms)*
                    }
                }
            })
        }
        (None, Kind::From) => {
            let arms = data
                .variants
                .iter()
                .map(|variant| {
                    if !matches!(variant.fields, Fields::Unit) {
                        return Err(syn::Error::new(
                            variant.ident.span(),
                            "data-carrying enum variants need #[ntek(tag = \"...\")]",
                        ));
                    }
                    let ident = &variant.ident;
                    let wire = variant_wire(variant, container.rename_all)?;
                    Ok(quote! { #wire => Ok(Self::#ident), })
                })
                .collect::<syn::Result<Vec<_>>>()?;
            Ok(quote! {
                fn from_json_value(v: &::ntek::Value) -> ::ntek::Result<Self> {
                    match v {
                        ::ntek::Value::Str(s) => match s.as_str() {
                            #(#arms)*
                            other => Err(::ntek::Error::host(
                                ::std::format!("unknown variant `{other}`"))),
                        },
                        other => Err(::ntek::Error::host(
                            ::std::format!("expected a string, got {}", other.type_of()))),
                    }
                }
            })
        }
    }
}

fn tagged_to_arm(
    variant: &Variant,
    container: &ContainerAttrs,
    tag: &str,
) -> syn::Result<TokenStream2> {
    let ident = &variant.ident;
    let wire = variant_wire(variant, container.rename_all)?;
    match &variant.fields {
        Fields::Unit => Ok(quote! {
            Self::#ident => ::ntek::Value::json_object(::std::vec![
                (#tag, ::ntek::Value::Str(::std::string::ToString::to_string(#wire).into())),
            ]),
        }),
        Fields::Named(_) => {
            let rule = variant_field_rule(variant, container)?;
            let infos = field_infos(&variant.fields, rule)?;
            let bindings: Vec<&Ident> = infos.iter().map(|i| i.ident.as_ref().unwrap()).collect();
            let stmts: Vec<TokenStream2> = infos
                .iter()
                .map(|i| push_stmt(i, i.ident.as_ref().unwrap().to_token_stream(), true))
                .collect();
            Ok(quote! {
                Self::#ident { #(#bindings),* } => {
                    let mut pairs: ::std::vec::Vec<(&str, ::ntek::Value)> = ::std::vec![
                        (#tag, ::ntek::Value::Str(::std::string::ToString::to_string(#wire).into())),
                    ];
                    #(#stmts)*
                    ::ntek::Value::json_object(pairs)
                }
            })
        }
        Fields::Unnamed(_) => Err(syn::Error::new(
            ident.span(),
            "tuple variants are not supported by #[ntek(tag = \"...\")]",
        )),
    }
}

fn tagged_from_arm(
    variant: &Variant,
    container: &ContainerAttrs,
    _tag: &str,
) -> syn::Result<TokenStream2> {
    let ident = &variant.ident;
    let wire = variant_wire(variant, container.rename_all)?;
    match &variant.fields {
        Fields::Unit => Ok(quote! {
            #wire => Ok(Self::#ident),
        }),
        Fields::Named(_) => {
            let rule = variant_field_rule(variant, container)?;
            let infos = field_infos(&variant.fields, rule)?;
            let assigns = infos.iter().map(|i| {
                let field_ident = i.ident.as_ref().unwrap();
                let expr = decode_expr(i);
                quote!(#field_ident: #expr)
            });
            Ok(quote! {
                #wire => Ok(Self::#ident { #(#assigns),* }),
            })
        }
        Fields::Unnamed(_) => Err(syn::Error::new(
            ident.span(),
            "tuple variants are not supported by #[ntek(tag = \"...\")]",
        )),
    }
}

// ---- #[ntek_fn] -------------------------------------------------------------

/// Register a Rust function as an ntek host function.
///
/// Expands to the original function plus `register_<fn_name>(engine)`, which
/// hosts call once:
///
/// ```ignore
/// #[ntek_fn]
/// /// Sums `f(item)` over a list.        // doc comment -> hover text
/// fn sum_by(items: Vec<Value>, f: Callback) -> Result<i64, Error> {
///     let mut total = 0;
///     for item in items { total += f.call(vec![item])?.as_i64().unwrap_or(0); }
///     Ok(total)
/// }
/// // host: ntek::register_sum_by(&mut engine);
/// ```
///
/// Signature rules:
/// - `&mut HostCtx` is injected (not a script argument).
/// - `Callback` is a script closure argument, callable in the body.
/// - Every other parameter converts with `FromValue` and declares its type
///   with `Typed`.
/// - The return converts with `IntoValue`; `Result<T, ntek::Error>` raises
///   a script runtime error on `Err`, and anything else (including
///   `Result<T, E>` for other `E`) becomes an ntek `result` value.
///
/// Options: `#[ntek_fn(name = "wire_name", ret = json)]` (`ret` overrides the
/// declared return type for types without a `Typed` impl: json, int, float,
/// bool, str, void).
#[proc_macro_attribute]
pub fn ntek_fn(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = TokenStream2::from(attr);
    let func = parse_macro_input!(item as ItemFn);
    expand_ntek_fn(attr, func)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

fn type_last_seg(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

fn is_host_ctx(ty: &Type) -> bool {
    match ty {
        Type::Reference(r) => {
            r.mutability.is_some() && type_last_seg(&r.elem).as_deref() == Some("HostCtx")
        }
        _ => false,
    }
}

fn is_callback(ty: &Type) -> bool {
    type_last_seg(ty).as_deref() == Some("Callback")
}

/// `State<T>` -> T: the app-state parameter, injected from the engine.
fn is_state(ty: &Type) -> Option<&Type> {
    let Type::Path(p) = ty else { return None };
    let seg = p.path.segments.last()?;
    if seg.ident != "State" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
        return None;
    };
    match args.args.first() {
        Some(syn::GenericArgument::Type(inner)) => Some(inner),
        _ => None,
    }
}

fn simple_type(name: &str, span: proc_macro2::Span) -> syn::Result<Type> {
    let tokens = match name {
        "json" => quote!(::ntek::Type::Json),
        "int" => quote!(::ntek::Type::Int),
        "float" => quote!(::ntek::Type::Float),
        "bool" => quote!(::ntek::Type::Bool),
        "str" => quote!(::ntek::Type::Str),
        "void" => quote!(::ntek::Type::Void),
        other => {
            return Err(syn::Error::new(
                span,
                format!("unknown type `{other}` (json, int, float, bool, str, void)"),
            ));
        }
    };
    syn::parse2(tokens)
}

/// Split a return type into (success type, raises-on-error?).
fn classify_return(ty: &Type) -> syn::Result<(TokenStream2, bool)> {
    if type_last_seg(ty).as_deref() == Some("Result") {
        if let Type::Path(p) = ty {
            if let Some(seg) = p.path.segments.last() {
                if let syn::PathArguments::AngleBracketed(args) = &seg.arguments {
                    let types: Vec<&Type> = args
                        .args
                        .iter()
                        .filter_map(|a| match a {
                            syn::GenericArgument::Type(t) => Some(t),
                            _ => None,
                        })
                        .collect();
                    match types.as_slice() {
                        // `ntek::Result<T>` = Result<T, ntek::Error>
                        [ok] => return Ok((quote!(#ok), true)),
                        [ok, e] if type_last_seg(e).as_deref() == Some("Error") => {
                            return Ok((quote!(#ok), true));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok((quote!(#ty), false))
}

fn expand_ntek_fn(attr: TokenStream2, func: ItemFn) -> syn::Result<TokenStream2> {
    use syn::parse::Parser;

    let mut wire_name: Option<String> = None;
    let mut ret_override: Option<Type> = None;
    if !attr.is_empty() {
        let opts = Punctuated::<MetaNameValue, Token![,]>::parse_terminated.parse2(attr)?;
        for opt in opts {
            let key = opt
                .path
                .get_ident()
                .map(|i| i.to_string())
                .unwrap_or_default();
            // Values are a string literal or a bare ident: `name = "x"`,
            // `ret = json`.
            let (text, span) = match &opt.value {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) => (s.value(), s.span()),
                Expr::Path(p) if p.path.get_ident().is_some() => {
                    let id = p.path.get_ident().unwrap();
                    (id.to_string(), id.span())
                }
                other => {
                    return Err(syn::Error::new(
                        other.span(),
                        "ntek_fn option values must be a string or an identifier",
                    ));
                }
            };
            match key.as_str() {
                "name" => wire_name = Some(text),
                "ret" => ret_override = Some(simple_type(&text, span)?),
                other => {
                    return Err(syn::Error::new(
                        opt.path.span(),
                        format!("unknown ntek_fn option `{other}` (name, ret)"),
                    ));
                }
            }
        }
    }

    let fn_ident = func.sig.ident.clone();
    let reg_ident = syn::Ident::new(&format!("register_{fn_ident}"), fn_ident.span());
    let wire = wire_name.unwrap_or_else(|| fn_ident.to_string());
    let vis = func.vis.clone();

    // `///` lines become the host function's hover documentation.
    let mut doc_lines: Vec<String> = Vec::new();
    for a in &func.attrs {
        if a.path().is_ident("doc") {
            if let Meta::NameValue(nv) = &a.meta {
                if let Expr::Lit(ExprLit {
                    lit: Lit::Str(s), ..
                }) = &nv.value
                {
                    doc_lines.push(s.value().trim().to_string());
                }
            }
        }
    }
    let doc = doc_lines.join("\n");

    let mut param_types: Vec<TokenStream2> = Vec::new();
    let mut bindings: Vec<TokenStream2> = Vec::new();
    let mut call_args: Vec<TokenStream2> = Vec::new();
    let mut has_ctx = false;
    let mut has_callback = false;
    let mut has_state = false;
    let mut state_types: Vec<&Type> = Vec::new();

    for input in &func.sig.inputs {
        let FnArg::Typed(pt) = input else {
            return Err(syn::Error::new(
                input.span(),
                "ntek_fn cannot register a function with a `self` receiver",
            ));
        };
        let Pat::Ident(pi) = &*pt.pat else {
            return Err(syn::Error::new(
                pt.pat.span(),
                "ntek_fn parameters must be simple identifiers",
            ));
        };
        let ident = pi.ident.clone();
        let ty = &*pt.ty;
        if is_host_ctx(ty) {
            has_ctx = true;
            call_args.push(quote!(__ctx));
            continue;
        }
        if let Some(inner) = is_state(ty) {
            has_state = true;
            state_types.push(inner);
            bindings.push(quote! {
                let #ident = __ctx.state::<#inner>().ok_or_else(|| ::ntek::Error::host(
                    format!(
                        "no application state of type `{}` was set (Engine::set_state)",
                        stringify!(#inner)
                    ),
                ))?;
            });
            call_args.push(quote!(#ident));
            continue;
        }
        if is_callback(ty) {
            if has_callback {
                return Err(syn::Error::new(
                    ty.span(),
                    "only one `Callback` parameter is supported per ntek_fn",
                ));
            }
            has_callback = true;
            // Typed as `fn(json) -> void`: any lambda fits (its value, if
            // any, still reaches the host through `Callback::call`).
            param_types.push(quote!(::ntek::Type::Function(
                vec![::ntek::Type::Json],
                Box::new(::ntek::Type::Void),
            )));
            bindings.push(quote! {
                let mut #ident = __ctx.callback(
                    __it.next().ok_or_else(|| ::ntek::Error::host("missing argument"))?,
                );
            });
            call_args.push(quote!(#ident));
            continue;
        }
        param_types.push(quote!(<#ty as ::ntek::Typed>::ntek_type()));
        bindings.push(quote! {
            let #ident = <#ty as ::ntek::FromValue>::from_value(
                __it.next().ok_or_else(|| ::ntek::Error::host("missing argument"))?,
            )?;
        });
        call_args.push(quote!(#ident));
    }
    if has_ctx && has_callback {
        return Err(syn::Error::new(
            func.sig.span(),
            "`&mut HostCtx` and `Callback` cannot be combined: the callback borrows the context",
        ));
    }

    let (ok_ty, raises) = match &func.sig.output {
        ReturnType::Default => (quote!(()), false),
        ReturnType::Type(_, ty) => classify_return(ty)?,
    };
    let ret_type = match &ret_override {
        Some(t) => quote!(#t),
        None => quote!(<#ok_ty as ::ntek::Typed>::ntek_type()),
    };
    let call = quote!(#fn_ident(#(#call_args),*));
    let body_expr = if raises {
        quote!(match #call {
            Ok(__v) => Ok(::ntek::IntoValue::into_value(__v)),
            Err(__e) => Err(__e),
        })
    } else {
        quote!(Ok(::ntek::IntoValue::into_value(#call)))
    };
    let iter = if bindings.is_empty() {
        quote!()
    } else {
        quote!(let mut __it = __args.iter().cloned();)
    };
    let doc_reg = if doc.is_empty() {
        quote!()
    } else {
        quote!(engine.set_host_doc(#wire, #doc);)
    };

    // Fail at registration (startup), not deep inside a later call, when a
    // `State<T>` parameter's state was never set.
    let state_checks = state_types.iter().map(|t| {
        quote! {
            assert!(
                engine.state::<#t>().is_some(),
                "no application state of type `{}` was set: call Engine::set_state before registering this function",
                stringify!(#t),
            );
        }
    });

    let register = if has_ctx || has_callback || has_state {
        quote! {
            #vis fn #reg_ident(engine: &mut ::ntek::Engine) {
                #(#state_checks)*
                engine.register_callback_fn(
                    #wire,
                    vec![#(#param_types),*],
                    #ret_type,
                    |__ctx: &mut ::ntek::host::HostCtx<'_>, __args: &[::ntek::Value]|
                        -> ::ntek::Result<::ntek::Value> {
                        #iter
                        #(#bindings)*
                        #body_expr
                    },
                );
                #doc_reg
            }
        }
    } else {
        quote! {
            #vis fn #reg_ident(engine: &mut ::ntek::Engine) {
                engine.register_raw_fn(
                    #wire,
                    vec![#(#param_types),*],
                    #ret_type,
                    |__args: &[::ntek::Value]| -> ::ntek::Result<::ntek::Value> {
                        #iter
                        #(#bindings)*
                        #body_expr
                    },
                );
                #doc_reg
            }
        }
    };

    Ok(quote! {
        #func
        #register
    })
}

// ---- register_all! ----------------------------------------------------------

/// Register several `#[ntek_fn]` functions in one place:
///
/// ```ignore
/// let mut engine = Engine::new();
/// ntek::register_all!(&mut engine, sum_doubled, each, make_reply);
/// ```
///
/// Expands to one `register_<name>(&mut *engine)` call per name, so the
/// registration list lives in a single spot. The generated functions must
/// be in scope at the call site.
#[proc_macro]
pub fn register_all(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as RegisterAllInput);
    let engine = &input.engine;
    let calls = input.fns.iter().map(|f| {
        let reg = syn::Ident::new(&format!("register_{f}"), f.span());
        quote!(#reg(&mut *__engine);)
    });
    quote!({
        let __engine: &mut ::ntek::Engine = #engine;
        #(#calls)*
    })
    .into()
}

struct RegisterAllInput {
    engine: syn::Expr,
    fns: Vec<syn::Ident>,
}

impl syn::parse::Parse for RegisterAllInput {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let engine: syn::Expr = input.parse()?;
        let mut fns = Vec::new();
        while input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            fns.push(input.parse()?);
        }
        Ok(Self { engine, fns })
    }
}

// ---- reg! -------------------------------------------------------------------

/// Collect `#[ntek_fn]` registrations for `Engine::register` (the
/// builder-style form):
///
/// ```ignore
/// let mut engine = Engine::new();
/// engine
///     .register(ntek::reg![sum_doubled, each])
///     .register(ntek::reg![other_stuff]);
/// ```
#[proc_macro]
pub fn reg(input: TokenStream) -> TokenStream {
    use syn::parse::Parser;
    let names = match Punctuated::<syn::Ident, Token![,]>::parse_terminated.parse(input) {
        Ok(names) => names,
        Err(e) => return e.to_compile_error().into(),
    };
    let regs = names.iter().map(|f| {
        let reg = syn::Ident::new(&format!("register_{f}"), f.span());
        quote!(#reg as fn(&mut ::ntek::Engine))
    });
    quote!(vec![#(#regs),*]).into()
}
