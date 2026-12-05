use proc_macro::TokenStream;
use quote::quote;
use syn::{parse::Parse, parse::ParseStream, parse_macro_input, punctuated::Punctuated, Expr, LitStr, Token};

struct MacroArgs {
    args: Punctuated<Expr, Token![,]>,
}

impl Parse for MacroArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let args = Punctuated::<Expr, Token![,]>::parse_terminated(input)?;
        Ok(Self { args })
    }
}

/// event_store!(CTX, "event_id", EventStruct { ... })
///
/// Expands to:
/// - Serialize the struct with AnchorSerialize
/// - Base64-encode the bytes
/// - CPI call: evt_store_srv::cpi::emit(CTX, data_b64, "event_id".to_string())
///
/// Notes:
/// - The second argument is the `event_id` registered in evt-store-hub. It is
///   an explicit string literal: renaming the struct does not change the id,
///   and the id is what the backend routes on. The backend keys it on
///   `(caller_program, event_id)`.
/// - The third argument MUST be a struct literal so the schema can be matched
///   to the IDL anchor build writes for `#[event]` structs.
/// - Caller crate must depend on `anchor-lang` and `base64` crates, and have `evt_store_srv` CPI in scope.
/// - Since the emission fee, the `evt_store_srv::cpi::accounts::Emit` context
///   must carry two more accounts: `payer` (signer paying 2 000 lamports) and
///   `fees_pda` (the shared fee account, seeds `["fees"]`). The macro does not
///   touch accounts: they come from the `CpiContext` the caller builds.
#[proc_macro]
pub fn event_store(input: TokenStream) -> TokenStream {
    // Parse `CTX, "event_id", event_expr`
    let args = parse_macro_input!(input as MacroArgs);
    if args.args.len() != 3 {
        return syn::Error::new_spanned(
            args.args.into_iter().next().unwrap_or_else(|| syn::parse_quote! { () }),
            "event_store! expects exactly 3 arguments: (CTX, \"event_id\", EventStruct { ... })",
        )
        .to_compile_error()
        .into();
    }

    let mut iter = args.args.into_iter();
    let ctx_expr: Expr = iter.next().unwrap();
    let event_id_expr: Expr = iter.next().unwrap();
    let event_expr: Expr = iter.next().unwrap();

    // L'event_id doit être un littéral de chaîne : c'est une clé de routage
    // stable, pas une valeur calculée à l'exécution.
    let event_id: LitStr = match &event_id_expr {
        Expr::Lit(lit) => match &lit.lit {
            syn::Lit::Str(s) => s.clone(),
            _ => {
                return syn::Error::new_spanned(
                    &event_id_expr,
                    "The event_id argument to event_store! must be a string literal, e.g. \"transfer_v1\"",
                )
                .to_compile_error()
                .into();
            }
        },
        _ => {
            return syn::Error::new_spanned(
                &event_id_expr,
                "The event_id argument to event_store! must be a string literal, e.g. \"transfer_v1\"",
            )
            .to_compile_error()
            .into();
        }
    };

    // Le payload doit être un littéral de struct : le schéma de l'IDL est celui
    // de la struct, et la forme littérale garantit que le type est explicite.
    if !matches!(&event_expr, Expr::Struct(_)) {
        return syn::Error::new_spanned(
            &event_expr,
            "Third argument to event_store! must be a struct literal",
        )
        .to_compile_error()
        .into();
    }

    // Build the expanded code
    let expanded = quote! {{
        // Serialize the event into a fresh `Vec`. Anchor 1.x exposes
        // `AnchorSerialize` as the plain `borsh::BorshSerialize` trait, which
        // only provides `serialize(&mut writer)`: no `try_to_vec` helper.
        let __es_bytes: ::std::vec::Vec<u8> = {
            use ::anchor_lang::AnchorSerialize as _;
            let mut __es_buf: ::std::vec::Vec<u8> = ::std::vec::Vec::new();
            (#event_expr).serialize(&mut __es_buf)?;
            __es_buf
        };

        // Base64-encode
        let __es_data_b64: ::std::string::String = {
            use ::base64::Engine as _;
            ::base64::engine::general_purpose::STANDARD.encode(__es_bytes)
        };

        // Stable event id registered in evt-store-hub
        let __es_event_type: ::std::string::String = ::std::string::String::from(#event_id);

        let __es_ctx = #ctx_expr;
        // CPI to evt_store_srv::emit
        ::evt_store_srv::cpi::emit(__es_ctx, __es_data_b64, __es_event_type)
    }};

    TokenStream::from(expanded)
}
