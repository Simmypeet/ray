//! Derives `rayc_diagnostic::Codable` and `rayc_diagnostic::Report`.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Attribute, Data, DeriveInput, Error, Ident, Index, Member, Result, Variant, parse_macro_input,
};

/// Derives `Codable` and registers the code, named after the type or, for an
/// enum, each variant in snake case and owned by the crate.
///
/// `#[code(name)]` on the type or a variant names its code explicitly.
#[proc_macro_derive(Codable, attributes(code))]
pub fn derive_codable(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_codable(&input).unwrap_or_else(Error::into_compile_error).into()
}

/// Derives `Report` for an enum grouping diagnostics, reporting each variant's
/// only field.
#[proc_macro_derive(Report)]
pub fn derive_report(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_report(&input).unwrap_or_else(Error::into_compile_error).into()
}

fn expand_codable(input: &DeriveInput) -> Result<TokenStream> {
    let ident = &input.ident;

    // each code with the path of the type or variant it is registered under
    let (body, registered) = match &input.data {
        Data::Struct(_) => {
            let code = code(code_name(&input.attrs)?, ident)?;
            (code.clone(), vec![(code, quote!(::core::stringify!(#ident)))])
        }

        Data::Enum(data) => {
            if let Some(name) = code_name(&input.attrs)? {
                return Err(Error::new_spanned(name, "an enum names its codes per variant"));
            }

            let mut arms = Vec::new();
            let mut registered = Vec::new();
            for variant in &data.variants {
                let variant_ident = &variant.ident;
                let code = code(code_name(&variant.attrs)?, variant_ident)?;

                arms.push(quote!(Self::#variant_ident { .. } => #code,));
                registered.push((
                    code,
                    quote!(::core::concat!(
                        ::core::stringify!(#ident),
                        "::",
                        ::core::stringify!(#variant_ident)
                    )),
                ));
            }

            (quote!(match self { #(#arms)* }), registered)
        }

        Data::Union(_) => {
            return Err(Error::new_spanned(ident, "unions cannot derive `Codable`"));
        }
    };

    let registrations = registered.iter().enumerate().map(|(index, (code, path))| {
        let name = format_ident!("REGISTRATION_{index}");
        quote! {
            #[::rayc_diagnostic::__private::linkme::distributed_slice(
                ::rayc_diagnostic::__private::REGISTRATIONS
            )]
            #[linkme(crate = ::rayc_diagnostic::__private::linkme)]
            static #name: ::rayc_diagnostic::Registration = ::rayc_diagnostic::Registration::new(
                #code,
                ::core::concat!(::core::module_path!(), "::", #path),
            );
        }
    });

    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics ::rayc_diagnostic::Codable for #ident #ty_generics #where_clause {
            fn code(&self) -> ::rayc_diagnostic::Code { #body }
        }

        const _: () = { #(#registrations)* };
    })
}

/// The code named `name`, or after `ident` when unnamed.
fn code(name: Option<Ident>, ident: &Ident) -> Result<TokenStream> {
    let name = match name {
        Some(name) => {
            let text = name.to_string();
            if !text
                .chars()
                .all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
            {
                return Err(Error::new_spanned(name, "a code is named in snake case"));
            }
            text
        }
        None => snake_case(ident),
    };

    Ok(quote!(::rayc_diagnostic::Code::new(::core::env!("CARGO_PKG_NAME"), #name)))
}

fn expand_report(input: &DeriveInput) -> Result<TokenStream> {
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            "only an enum grouping diagnostics derives `Report`",
        ));
    };

    let arms = data.variants.iter().map(report_arm).collect::<Result<Vec<_>>>()?;

    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics ::rayc_diagnostic::Report for #ident #ty_generics #where_clause {
            async fn report(
                &self,
                engine: &::rayc_diagnostic::__private::TrackedEngine,
            ) -> ::rayc_diagnostic::Rendered<::rayc_diagnostic::ByteIndex> {
                use ::rayc_diagnostic::Report as _;

                match self { #(#arms)* }
            }
        }
    })
}

fn report_arm(variant: &Variant) -> Result<TokenStream> {
    let mut fields = variant.fields.iter();
    let (Some(field), None) = (fields.next(), fields.next()) else {
        return Err(Error::new_spanned(
            &variant.ident,
            "a variant grouping a diagnostic must have exactly one field",
        ));
    };

    let ident = &variant.ident;
    let member = field.ident.clone().map_or_else(|| Member::Unnamed(Index::from(0)), Member::Named);

    Ok(quote!(Self::#ident { #member: diagnostic } => diagnostic.report(engine).await,))
}

fn code_name(attributes: &[Attribute]) -> Result<Option<Ident>> {
    let mut found = None;

    for attribute in attributes.iter().filter(|attribute| attribute.path().is_ident("code")) {
        if found.is_some() {
            return Err(Error::new_spanned(attribute, "duplicate `code` attribute"));
        }

        found = Some(attribute.parse_args::<Ident>()?);
    }

    Ok(found)
}

/// The default name of a code, keeping acronyms in one word.
fn snake_case(ident: &Ident) -> String {
    let chars = ident.to_string().chars().collect::<Vec<_>>();
    let mut name = String::new();

    for (index, &char) in chars.iter().enumerate() {
        if char.is_uppercase() && index > 0 {
            let previous = chars[index - 1];
            let next_is_lower = chars.get(index + 1).is_some_and(|next| next.is_lowercase());

            if !previous.is_uppercase() || next_is_lower {
                name.push('_');
            }
        }

        name.push(char.to_ascii_lowercase());
    }

    name
}
