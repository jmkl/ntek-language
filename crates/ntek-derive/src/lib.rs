//! Derive macros for [`ntek::ToJsonValue`] / [`ntek::FromJsonValue`]: convert
//! between a Rust struct/enum and the JSON-shaped subset of `ntek::Value`
//! without hand-writing field-by-field codecs.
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
    Attribute, Data, DeriveInput, Expr, Fields, Generics, Ident, Lit, Meta, Type, Variant,
    parse_macro_input, spanned::Spanned,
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

