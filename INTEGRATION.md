# Integrating evt-store into an Anchor program

This document is written for an AI agent (or a developer) who must wire
`evt-store` into a Solana program it does not know yet. It is self-contained:
follow it top to bottom and the integration will compile, emit, and be readable
over HTTP.

`evt-store` has two halves:

| Half | What it is | Where it runs |
| --- | --- | --- |
| `evt-store` (this crate) | A procedural macro that turns an event struct into a CPI to `evt-store-srv` | Inside your Anchor program |
| `evt-store-srv` | A deployed program that charges a fee and writes the payload as an on-chain log | Solana |
| `evt-store-hub` | An indexer + HTTP API that decodes the logs | A server (not yours to run for a basic integration) |

The macro does **not** talk to the indexer. It writes a log on chain; the
indexer reads it later. Your program never needs an API key, and never needs
network access.

---

## 0. Prerequisites

- Anchor CLI **1.2.2 or newer** (`anchor --version`). The indexer reads the
  IDL `events`/`types` sections, which older Anchor versions do not write.
- `anchor-lang` **1.2** in your program. `evt-store-srv` is built against it.
- The shared fee account must exist: the operator calls `init_fees` once on
  `evt-store-srv` after deployment. **There is no fallback.** If it was never
  called, every emission fails with a CPI error. Ask before assuming.

---

## 1. Dependencies

```toml
[dependencies]
anchor-lang = "1.2"
evt-store = "0.1"
evt-store-srv = { version = "0.1", features = ["cpi"] }
base64 = { version = "0.22", default-features = false, features = ["alloc"] }
```

The macro expansion references `anchor_lang`, `base64` and `evt_store_srv` at
**your** call site, so all three must be in scope of the calling crate.

---

## 2. Declare the event struct

The struct is the schema. Anchor writes it into the IDL under `events`/`types`,
and the indexer uses it to decode the payload.

```rust
use anchor_lang::prelude::*;

#[event]
pub struct Transfer {
    pub from: Pubkey,
    pub to: Pubkey,
    pub amount: u64,
}
```

Rules:

- `#[event]` is what makes `anchor build` publish the schema. A plain
  `#[derive(AnchorSerialize)]` struct works at runtime but the indexer cannot
  decode it.
- Fields must be `AnchorSerialize`-compatible: primitives, `Pubkey`, `String`,
  `Vec`, `Option`, fixed arrays, and **flat** structs/enums. Nested `defined`
  types are not decoded by the current indexer: the event is stored raw with
  `payload: null`. Prefer flat structs.
- Never log secrets. Everything becomes public.

---

## 3. Add the accounts

Each emitting instruction needs five extra accounts. The shape below is the
canonical one; copy it, adapt the names to your taste.

```rust
use anchor_lang::prelude::*;
use evt_store_srv::cpi::accounts::Emit;
use evt_store_srv::program::EvtStoreSrv;

/// Seeds of the shared fee account, identical to `FEES_SEED` in evt-store-srv.
pub const FEES_SEED: &[u8] = b"fees";

#[derive(Accounts)]
pub struct DoSomething<'info> {
    /// Whoever pays the emission fee. Your choice: a player, or a server key.
    #[account(mut)]
    pub payer: Signer<'info>,

    /// CHECK: this program itself, used as `caller_program` in the CPI.
    pub my_program: AccountInfo<'info>,

    pub evt_store_program: Program<'info, EvtStoreSrv>,

    /// CHECK: evt-store-srv's shared fee PDA. The seeds constraint proves the
    /// address belongs to evt-store-srv, not to your program.
    #[account(
        mut,
        seeds = [FEES_SEED],
        bump,
        seeds::program = evt_store_srv::ID,
    )]
    pub fees_pda: AccountInfo<'info>,

    pub system_program: Program<'info, System>,

    /// CHECK: the instructions sysvar. `emit` reads it to prove who calls.
    pub instruction_sysvar: UncheckedAccount<'info>,

    // ... your own accounts
}
```

Why each one:

- `payer` — pays **2,000 lamports** per emission. It must sign.
- `my_program` — must equal your program id and be executable. `emit` proves
  it: it compares the root of the transaction call chain (read from the
  instructions sysvar) with this key. A client passing anything else gets
  `InvalidCallerProgram`.
- `instruction_sysvar` — the instructions sysvar account
  (`SYSVAR_INSTRUCTIONS_PUBKEY` on the client). `emit` checks its id itself,
  so declare it `UncheckedAccount`. Without it the call cannot be verified.
- `fees_pda` — the single shared fee account, owned by `evt-store-srv`. The
  `seeds::program` constraint is mandatory: without it Anchor would derive the
  PDA under **your** program id and the CPI would fail.
- `evt_store_program` — the CPI target.

---

## 4. Emit

```rust
use evt_store::event_store;

pub fn handler(ctx: Context<DoSomething>, to: Pubkey, amount: u64) -> Result<()> {
    let cpi_ctx = CpiContext::new(
        ctx.accounts.evt_store_program.key(),
        Emit {
            caller_program: ctx.accounts.my_program.to_account_info(),
            payer: ctx.accounts.payer.to_account_info(),
            fees_pda: ctx.accounts.fees_pda.to_account_info(),
            system_program: ctx.accounts.system_program.to_account_info(),
            instruction_sysvar: ctx.accounts.instruction_sysvar.to_account_info(),
        },
    );

    event_store!(
        cpi_ctx,
        "transfer_v1",
        Transfer {
            from: ctx.accounts.payer.key(),
            to,
            amount,
        }
    )?;

    Ok(())
}
```

The macro expands to: serialize the struct with `AnchorSerialize` → base64 →
`evt_store_srv::cpi::emit(cpi_ctx, data_b64, "transfer_v1")`.

The three arguments are **exactly** three, and each has a constraint:

1. The CPI context, already built for `evt_store_srv::cpi::accounts::Emit`.
2. The `event_id`, as a **string literal**. Not a variable, not a constant.
3. The event, as a **struct literal** (`Transfer { … }`), not a variable.

---

## 5. Choose `event_id` correctly

`event_id` is a routing key, not a struct name. The indexer routes on
`(caller_program, event_id)`.

- Use lowercase, digits and underscores (`^[a-z0-9_]+$`), at most 64 chars.
- **Never reuse an `event_id` for a different schema.** Versions exist: a new
  version of the same `event_id` requires a new schema version registered on
  the server, and events recorded before keep the old one.
- Renaming the Rust struct must **not** change the `event_id`; that is the
  point of the explicit string.
- Good: `transfer_v1`, `order_filled_v2`. Bad: `Transfer`, `e1`.

---

## 6. Fees: what to tell the user

- **2,000 lamports per emission**, taken from `payer` **before** the log is
  written. No log is emitted without payment.
- The fee goes to one shared PDA (`["fees"]` under `evt-store-srv`), not to
  your program. You cannot read a per-program balance from it.
- `withdraw_fees` on `evt-store-srv` is reserved to its upgrade authority. Your
  program has no claim on the fees.
- If `payer` has less than 2,000 lamports, the instruction fails with
  `InsufficientFee`.
- An invalid payload costs nothing: `emit` decodes before charging.

---

## 7. Client side

The instruction needs your program id passed as `my_program`:

```ts
const [feesPda] = PublicKey.findProgramAddressSync(
  [Buffer.from('fees')],
  new PublicKey('Htor6YTegN8f8R6hzKmCc8mGzrWuEEMSGnzff574uypY'), // evt-store-srv
);

await program.methods
  .doSomething(to, amount)
  .accounts({
    payer: wallet.publicKey,
    myProgram: program.programId,
    evtStoreProgram: EVT_STORE_SRV_ID,
    feesPda,
    systemProgram: SystemProgram.programId,
  })
  .rpc();
```

Derive `feesPda` under **`evt-store-srv`'s** id, never your own. This is the
single most common integration mistake.

---

## 8. Server side (evt-store-hub)

The on-chain part is done once the instruction lands. To read events over
HTTP, the program must be registered:

```bash
# 1. Register the program with its IDL (produces the struct schemas).
curl -X POST https://evt-store.net/api/programs \
  -H "Authorization: Bearer esk_..." -H 'Content-Type: application/json' \
  -d '{"programId":"<your program id>","name":"My program","idl":<target/idl/*.json>}'

# 2. Declare each event_id emitted by the macro, mapped to its struct.
curl -X POST https://evt-store.net/api/programs/<internal id>/schemas \
  -H "Authorization: Bearer esk_..." -H 'Content-Type: application/json' \
  -d '{"programId":"<your program id>","eventId":"transfer_v1","structName":"Transfer"}'

# 3. Read.
curl "https://evt-store.net/api/events?programId=<your program id>" \
  -H "Authorization: Bearer esk_..."
```

Step 2 is not optional. Without it the indexer knows the struct name
(`Transfer`) but not the routing key (`transfer_v1`), and every event arrives
with `payload: null`.

The indexer watches programs through a Helius raw webhook configured on your
program id. If the server operator has not added your program to a webhook, no
event will ever be indexed. Confirm this rather than guessing.

---

## 9. Known pitfalls

These were all hit in practice. Check each one before reporting a bug.

1. **Wrong PDA owner.** `fees_pda` derived under your program instead of
   `evt-store-srv` → `ConstraintSeeds` or an account-not-found error.
2. **`init_fees` never called.** `emit` fails; the fee account was supposed to
   be created once by the operator. There is no `init_if_needed`.
3. **`event_id` not declared on the server.** Events are stored with
   `payload: null`. The on-chain log is correct; only decoding is missing.
4. **Program not in the webhook.** Nothing is indexed at all.
5. **Nested structs.** The current decoder handles flat types only. Keep event
   structs flat.
6. **A different `event_id` for the same data**, or the same `event_id` for
   changed fields. Both break the history.
7. **Failed transactions are not indexed.** A transaction that fails after the
   fee is paid leaves no event. Do not design a flow where the only proof of an
   action is an event from a transaction that can fail afterwards.
8. **`realloc` on an owned account.** Unrelated to evt-store, but frequent: a
   `realloc` to the same size makes Anchor fail with `AccountDidNotSerialize`.
   Allocate the final size at `init`.

---

## 10. Checklist

Before saying "integration done":

- [ ] `anchor build` succeeds and `target/idl/<program>.json` contains every
      event struct under `events` and `types`.
- [ ] Each `event_store!` call has exactly three arguments, with a string
      literal as the second.
- [ ] Every emitting instruction carries the six accounts (`payer`,
      `my_program`, `evt_store_program`, `fees_pda`, `system_program`,
      `instruction_sysvar`).
- [ ] The emission happens at a call depth <= 4 (root = depth 1). Beyond
      depth 5 the runtime stops exposing the current instruction and the
      caller check cannot run.
- [ ] The client derives `feesPda` from `evt-store-srv`'s program id.
- [ ] The fee account exists on the target cluster (`init_fees` was called).
- [ ] Running one emission on devnet succeeds and the transaction logs contain
      a `Program data: ...` line.
- [ ] The program is registered and every `event_id` declared on the hub.
- [ ] `GET /events?programId=...` returns the event with a non-null `payload`.

---

## Reference

- Macro source and examples: <https://github.com/solTrust/evt-store>
- `evt-store-srv` program id (devnet): `Htor6YTegN8f8R6hzKmCc8mGzrWuEEMSGnzff574uypY`
- License: AGPL-3.0-only
