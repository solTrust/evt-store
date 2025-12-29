use proc_macro::TokenStream;
use quote::quote;
use syn::{parse::Parse, parse::ParseStream, parse_macro_input, punctuated::Punctuated, Expr, Token};

struct MacroArgs {
    args: Punctuated<Expr, Token![,]>,
}

impl Parse for MacroArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let args = Punctuated::<Expr, Token![,]>::parse_terminated(input)?;
        Ok(Self { args })
    }
}

/// event_store!(CTX, EventStruct { ... })
///
/// Expands to:
/// - Serialize the struct with AnchorSerialize
/// - Base64-encode the bytes
/// - CPI call: evt_store_srv::cpi::emit(CTX, data_b64, "EventStruct".to_string())
///
/// Notes:
/// - The second argument MUST be a struct literal so we can derive the type name.
/// - Caller crate must depend on `anchor-lang` and `base64` crates, and have `evt_store_srv` CPI in scope.
#[proc_macro]
pub fn event_store(input: TokenStream) -> TokenStream {
    // Parse `CTX, event_expr`
    let args = parse_macro_input!(input as MacroArgs);
    if args.args.len() != 2 {
        return syn::Error::new_spanned(
            args.args.into_iter().next().unwrap_or_else(|| syn::parse_quote! { () }),
            "event_store! expects exactly 2 arguments: (CTX, EventStruct { ... })",
        )
        .to_compile_error()
        .into();
    }

    let mut iter = args.args.into_iter();
    let ctx_expr: Expr = iter.next().unwrap();
    let event_expr: Expr = iter.next().unwrap();

    // Determine the struct type name from the expression; require a struct literal
    let type_name_str = match &event_expr {
        Expr::Struct(es) => {
            // Use the last segment of the path as the type name
            es.path.segments.last().map(|s| s.ident.to_string())
        }
        _ => None,
    };

    let type_name_str = match type_name_str {
        Some(s) => s,
        None => {
            return syn::Error::new_spanned(
                &event_expr,
                "Second argument to event_store! must be a struct literal so we can infer the event type name",
            )
            .to_compile_error()
            .into();
        }
    };

    // Prepare a string literal token for the event type name
    let type_name_lit = syn::LitStr::new(&type_name_str, proc_macro2::Span::call_site());

    // Build the expanded code
    let expanded = quote! {{
        // Serialize event to bytes using AnchorSerialize
        let __es_bytes: ::std::vec::Vec<u8> = ::anchor_lang::AnchorSerialize::try_to_vec(&#event_expr)
            .expect("event_store!: AnchorSerialize::try_to_vec failed");

        // Base64-encode
        let __es_data_b64: ::std::string::String = {
            use ::base64::Engine as _;
            ::base64::engine::general_purpose::STANDARD.encode(__es_bytes)
        };

        // Event type name from struct identifier
        let __es_event_type: ::std::string::String = ::std::string::String::from(#type_name_lit);

        // CPI to evt_store_srv::emit
        ::evt_store_srv::cpi::emit(#ctx_expr, __es_data_b64, __es_event_type)
    }};

    TokenStream::from(expanded)
}
