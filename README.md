evt-store
=========

Procedural macro to emit events to an external evt-store service from Anchor (Solana) programs via CPI. It serializes your event struct with `AnchorSerialize`, base64‑encodes the bytes, and calls `evt_store_srv::cpi::emit(ctx, data_b64, event_type)` for you.

Status
------
Experimental. API may change.

Installation
------------
Add to your Anchor program's `Cargo.toml`:

```toml
[dependencies]
evt-store = "0.1"
anchor-lang = "1.2" # evt-store-srv targets Anchor 1.2
base64 = { version = "0.22", default-features = false, features = ["alloc"] }
```

Notes:
- The macro expansion references `anchor_lang`, `base64`, and `evt_store_srv` at your call site. Ensure they are available in your program.
- MSRV: Rust 1.70+ (Edition 2021).

Usage
-----
```rust
use anchor_lang::prelude::*;
use evt_store::event_store;

#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct Transfer {
    pub from: Pubkey,
    pub to: Pubkey,
    pub amount: u64,
}

pub fn handler(ctx: Context<SomeCtx>, from: Pubkey, to: Pubkey, amount: u64) -> Result<()> {
    // 2e argument : l'event_id enregistré dans evt-store-hub.
    // 3e argument : la struct littérale, dont le schéma vient de l'IDL.
    event_store!(ctx.accounts.evt_store_ctx(), "transfer_v1", Transfer { from, to, amount })?;
    Ok(())
}
```

What the macro does under the hood:
- serializes the event with `AnchorSerialize` (`BorshSerialize`) into bytes
- base64‑encodes the bytes
- uses the `event_id` string literal as the event type
- performs `::evt_store_srv::cpi::emit(ctx, data_b64, event_id)`

Emission fee
-------------
Each call costs **2,000 lamports**, paid by the `payer` account of the CPI
context (the developer chooses who signs: a player or a server key of their
app). The fee goes to the shared fee account, a PDA of `evt-store-srv` with
seed `"fees"`.

```rust
// Add these to the CpiContext you pass to event_store!:
let [fees_pda, _bump] =
    Pubkey::find_program_address(&[b"fees"], &evt_store_srv::ID);
let cpi_ctx = CpiContext::new(
    ctx.accounts.evt_store_program.key(),
    evt_store_srv::cpi::accounts::Emit {
        caller_program: ctx.accounts.my_program.to_account_info(),
        payer: ctx.accounts.payer.to_account_info(),   // signer
        fees_pda: /* the account at fees_pda */,
        system_program: ctx.accounts.system_program.to_account_info(),
        instruction_sysvar: ctx.accounts.instruction_sysvar.to_account_info(),
    },
);
```

`evt_store_srv` does not trust `caller_program`: it proves the call comes from
it using the stack height and the instructions sysvar, and only then logs the
pubkey. Keep the emission at a call depth <= 4 for the check to run.

The fee account must have been created by the operator with `init_fees`
before any emission; it is not created automatically. See
`evt-store-hub/DECISIONS.md` D-001 and D-006 for the rationale.

Macro contract
--------------
- Call as `event_store!(CTX, "event_id", EventStruct { ... })` — exactly three
  arguments.
- The second argument MUST be a string literal. It is a stable routing key:
  renaming the struct does not change the id, and evt-store-hub routes on
  `(caller_program, event_id)`. Declare the payload struct with `#[event]` so
  `anchor build` (CLI 1.2.2+) writes its schema into the IDL `events`/`types`.
- The third argument MUST be a struct literal.
- Ensure your struct implements `AnchorSerialize`.
- Your program must have access to the CPI interface `evt_store_srv::cpi::emit`.

License
-------
AGPL-3.0-only. See `LICENSE`.

Security
--------
This crate is intended for on-chain programs. Carefully validate any data you log and ensure emitted events do not leak sensitive information.

Contributing
------------
Issues and PRs welcome. By contributing you agree that your contributions are licensed under the AGPL-3.0-only license of this repository.
