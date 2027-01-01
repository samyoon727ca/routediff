# RouteDiff

**Find every request an ingress-nginx → Gateway API migration changes, name the manifest lines that decide it, and reproduce it byte-for-byte on the real pinned proxies. Everything runs locally, with no cluster.**

> Status: final Milestone 1 charter from the three-head review. Changes to the contract, the verdict ladder or the PR plan require owner approval.

## Who installs it and why

Platform engineers, SREs and DevEx teams moving from the retired community ingress-nginx controller to Gateway API on Envoy Gateway. They first produce Gateway manifests, by hand or with ingress2gateway. Before shifting traffic, they run RouteDiff on the old Ingress directory and the proposed Gateway directory, locally or in CI. RouteDiff needs no cluster, kubeconfig or credentials. Its only network access is a one-time, digest-pinned runtime download.

For every changed behavior, a reviewer receives:

- the shortest concrete request that shows the change;
- both decisions: response, backend and exact forwarded path;
- the file and line of every manifest field that contributed;
- a byte-level observation of that request on both real proxies;
- when the cause lives in another file, a single-edit experiment that confirms it.

## The first 60 seconds

```console
$ routediff pack fetch            # one-time, digest-verified; the only networked command
$ routediff diff fixtures/demo/old fixtures/demo/new --out out/

contract  GET · HTTP/1.1 · port 80 · 5 declared hosts · paths D_canon/v1
runtime   ingress-nginx ‹pinned› · Envoy Gateway ‹pinned› · Envoy ‹pinned› · lock ‹sha›

‹e›  classes  EQUIVALENT · PROBED    model-equal; ‹p› probes matched on both proxies
‹d›  classes  DIVERGED · REPRODUCED
‹u›  regions  UNMODELLED             configuration-snippet · ambiguous capture
‹t›  regions  ORDER-DEPENDENT        blog-a.yaml / blog-b.yaml tie on shop.test
  1  rule     REJECTED               legacy-route.yaml:12  lookahead is not valid RE2
outside contract  query · %-encoding · // · dot segments · HTTPS  (‹o› observations recorded)

excerpt — 3 of ‹d› findings

[api.test C-19a0] GET /api/                                forwarded path differs
  BOTH orders-svc:8080
  OLD  → /    api.yaml:9               rewrite-target /$2
  NEW  → //   orders-filter.yaml:11    ReplaceRegexMatch ^/api(.*)$ → /\1
  CAUSE DIRECT

[docs.test C-3b55] GET /apple                              response differs
  OLD  docs-svc:80     docs.yaml:11          ~* ^/app  (use-regex)
  NEW  404 no route    docs-route.yaml:14    PathPrefix /app matches whole segments only
  CAUSE DIRECT

[shop.test C-7d1e] GET /CART                               backend differs
  OLD  checkout-svc:80     cart.yaml:14              ~* ^/cart  (host-wide regex mode)
  NEW  storefront-svc:80   storefront-route.yaml:21  PathPrefix /
  CAUSE CONFIRMED  promo.yaml:8  nginx.ingress.kubernetes.io/rewrite-target
        ablated in an ephemeral copy → OLD storefront-svc:80 · ELIMINATES_CLASS
        non-vacuity: /cart still → checkout-svc:80 on both proxies

verdict DIVERGED (also INCOMPLETE) · exit 1

$ routediff replay --old fixtures/demo/old --new fixtures/demo/new out/witnesses.json
‹d›/‹d› witnesses reproduced · exit 1
```

The `‹…›` values are not promises. They are whatever the checked-in corpus actually partitions into, and PR6 freezes them in `fixtures/demo/golden/`. Findings are ordered by host, then by shortlex witness. Classes, regions and rejected rules are counted separately, so hundreds of equivalent classes never offset one divergence. RouteDiff writes the model report before the harness starts. Verification then upgrades evidence labels in place without changing class IDs.

## Why this exists

A migration can keep every route name and backend while changing which requests reach them. An annotation on one Ingress can silently make every path on its host a case-insensitive regex prefix. A segment-aware `PathPrefix /app` stops matching `/apple`. A rewrite that looks equivalent can forward `//orders`.

| Existing approach | What it does | What RouteDiff adds |
|---|---|---|
| ingress2gateway | Converts manifests | Checks the behavior of the converted manifests |
| Annotation audits | List risky annotations | Compute exactly which requests each one affects |
| Fixed request-corpus tests | Execute requests someone wrote down | Derive separating requests nobody wrote down |
| Gateway API conformance, `egctl` | Establish implementation behavior; expose generated config | Use those same pinned implementations as ground truth for *your* two configurations |

What RouteDiff contributes is the combination of four things:

- exact comparison of ordered routing languages over a published request domain;
- exact fixed-offset rewrite comparison;
- byte-level reproduction on the real controllers;
- experimentally confirmed cross-file causes.

## M1 request contract

### Inputs

`routediff diff OLD_DIR NEW_DIR [--gateway ns/name] [--model-only] [--out DIR] [--max-experiments N]`

- `OLD_DIR` holds Ingress and IngressClass resources for the pinned ingress-nginx, plus any Services.
- `NEW_DIR` holds one Gateway, its GatewayClass, HTTPRoutes and Envoy Gateway `HTTPRouteFilter`s, plus any Services.
- Services are read from both directories. Referenced Services that are absent are synthesized as ClusterIP for the harness and listed in the report. A named port requires its Service; without one, the backend component is `UNMODELLED`.
- Ingress selection follows the pinned controller's class rules. Unselected Ingresses are listed as `NOT_SELECTED`. A missing GatewayClass is synthesized from pinned defaults and reported.
- Input errors exit 64 with source spans. These are: malformed YAML, routing kinds from the other dialect, conflicting duplicate objects, no selectable Gateway, or several Gateways without `--gateway`. Identical duplicate documents are deduplicated, and both spans are kept.
- Controller-global configuration in the inputs is inventoried and taints its whole target region in M1. This covers the ingress-nginx ConfigMap and Envoy Gateway `EnvoyProxy`, `ClientTrafficPolicy`, `BackendTrafficPolicy` and other policy attachments. Otherwise the pinned controller defaults recorded in `runtime.lock` apply, and every report prints them.
- Git revision inputs are an M2 feature. M1 reads directories only.

### Request domain `D_canon/v1`

- `GET`, HTTP/1.1, origin-form target, plain HTTP on contract port 80 of each side, no body, one request at a time.
- `Host` is exactly one declared host, lowercase, without a port. Declared hosts are every concrete hostname on a selected Ingress rule, Gateway listener or attached HTTPRoute, on either side. Wildcard hostnames are matched against declared hosts and never expanded.
- The path is `/`, or one or more `/segment` items with an optional trailing `/`. A segment is one or more bytes from `[A-Za-z0-9._~-]`, and is never `.` or `..`. There is no query.

Named exclusions appear in every report:

- `QUERY`, `PERCENT_ENCODED`, `EMPTY_SEGMENT` (`//`), `DOT_SEGMENT`, `OTHER_BYTES`
- `UNDECLARED_HOST`, which includes hostless Ingress rules; ingress-nginx serves those only on its default server
- `HOST_VARIANT`, `NON_GET`, `TLS_TERMINATED`

Probes inside exclusions record observations, never predictions. They can never enlarge the domain.

### Decision components

| Component | Observable value |
|---|---|
| Response | `FORWARD` · `LOCAL(status)` · `REDIRECT(status, Location)` |
| Backend | `namespace/service:port` with the port resolved to a number; absent unless `FORWARD` |
| Forwarded path | Exact upstream request-target bytes; absent unless `FORWARD` |

Each component is compared and receives its own verdict. RouteDiff never predicts application-generated status codes. Echo upstreams make forwarding observable.

## Architecture and hard invariants

```
OLD_DIR, NEW_DIR → ResourceGraph (spans, dependencies) → OrderedRouter per host & side
  → winning regions → classes (old winner × new winner × component refinement) → model verdicts
  → isolated real-proxy harness → witnesses & probes → evidence tiers → experiments → reports
```

### I1 — Freeze the runtime

`runtime.lock` pins exact identities. Floating tags are forbidden. It records:

- the image digest of the final community ingress-nginx controller release;
- the newest Envoy Gateway v1.x release whose `egctl x translate` renders the golden corpus, including the slash-bearing `HTTPRouteFilter` `ReplaceRegexMatch` fixture: its `egctl` SHA-256 and the digest of the Envoy image that release ships with;
- etcd and kube-apiserver image digests compatible with that ingress-nginx;
- the `kubectl` SHA-256;
- every controller default the model relies on: `ssl-redirect`, `http-redirect-code`, regex ordering, and the path-normalization settings.

PR1 resolves and verifies these identities before any golden result is accepted.

`routediff pack fetch` is the only networked command. It pulls by digest, verifies everything, and stores a local cache of saved images and binaries. `routediff pack verify` is offline and fails closed. Any missing or mismatched artifact makes verified tiers unreachable for that run.

### I2 — Provenance before behavior

Every YAML document keeps its file, document index, and the byte span and line of every node RouteDiff reads. Every derived rule and decision carries a dependency set of `(resource, field)` pairs. Inventory is a pure function of the multiset of documents, so it is byte-identical under any file order, document order or identical duplication.

### I3 — Influence classes

| Class | Members | Treatment |
|---|---|---|
| MODELLED | `kubernetes.io/ingress.class`; `nginx.ingress.kubernetes.io/{use-regex, rewrite-target, ssl-redirect, force-ssl-redirect}`; the HTTPRoute features listed in I4 | Compiled into the router |
| CONTRACT-INERT | Closed allowlist of active keys that cannot affect any component inside the contract, each with a written justification. Examples: `proxy-body-size` (no body), `proxy-*-timeout` and `proxy-buffer*` (no timeouts or streaming), `enable-cors`/`cors-*` (headers not compared; OPTIONS excluded), `limit-*` (one request at a time) | Listed; no taint. A CI test shows probe observations are identical with and without each key |
| UNSUPPORTED | Every other key in `nginx.ingress.kubernetes.io/*` or `gateway.envoyproxy.io/*`; unsupported matches and filters; policy attachments; controller-global config | Taints its maximal influence region: location-scoped keys (e.g. `configuration-snippet`, `auth-url`) taint that Ingress's generated locations; server-scoped and unknown keys taint every host the resource declares; policies taint their target. Inventoried by name and span. Stripped from the harness copy, so snippets and auth hooks are never executed |
| INERT METADATA | Every key outside the active namespaces, e.g. `kubectl.kubernetes.io/*`, `meta.helm.sh/*`, `helm.sh/*`, `cert-manager.io/*`, `external-dns.alpha.kubernetes.io/*`, `argocd.argoproj.io/*` | Ignored and listed. A CI test shows rendered nginx.conf and xDS are byte-identical with and without them |

Taint never erases a known difference in another region.

### I4 — Ordered partition

For each host and side, the compiler emits an ordered list of priority levels. Each level holds one rule or a tie group. A rule's winning region is its language intersected with `D_canon`, minus every higher level. No-match is an explicit outcome.

**Tie groups.** A tie group holds rules of equal precedence whose relative order the manifests do not decide. Examples are duplicate paths across Ingresses, overlapping equal-length regex locations from different Ingresses, and equal-precedence HTTPRoute matches whose order depends on `creationTimestamp`.

- Within a tie group, the pairwise overlap of members with *different* decisions is `ORDER-DEPENDENT`, and both competitors are named. Overlaps with identical decisions resolve normally.
- RouteDiff never searches permutations and never invents timestamps.
- The fixture suite establishes which orders the content of the manifests actually decides.

**ingress-nginx semantics:**

- class selection and the per-host server merge;
- `Exact`/`Prefix`/`ImplementationSpecific` lowering exactly as the pinned controller renders it, including generated companions and regex-mode forms;
- host-wide regex mode: when any selected Ingress for a host sets `use-regex` or `rewrite-target`, every location on that host becomes a case-insensitive `~*` regex;
- descending path-length regex order, with nginx location selection lowered to first-match order;
- `404` for no match;
- `ssl-redirect` 308 with `Location: https://host/path` on locations owned by Ingresses whose `tls:` covers the host.

**Envoy Gateway semantics:**

- listener attachment, `allowedRoutes`, and hostname intersection with hostname-specificity precedence;
- `Exact` before the longest segment-aware `PathPrefix`, then rule order within a route;
- `RegularExpression` placement per the pinned implementation, because Gateway API leaves it implementation-specific;
- filters: `URLRewrite` `ReplaceFullPath`/`ReplacePrefixMatch`; `RequestRedirect` with scheme and status code only; `ExtensionRef` → `HTTPRouteFilter` `ReplaceRegexMatch` in the form described in I5;
- a single `backendRef`;
- `404` for no route.

Header, query and method matches, and multiple or weighted backends, are `UNMODELLED` on their rule's region.

**Regex front ends.**

- NEW side (RE2): known-invalid constructs → `REJECTED` with reason and span. These are lookaround, backreferences, possessive quantifiers and atomic groups. Valid syntax outside the M1 subset → `UNMODELLED`. The harness cross-checks every `REJECTED` claim: the pinned translator must not program that route.
- OLD side (PCRE): only the subset whose semantics are identical in PCRE and in RouteDiff's automata over the `D_canon` alphabet is modelled. That subset is literals, ASCII classes, `.`, groups, alternation, greedy and bounded quantifiers, `^`, `$` and `(?i)`. Everything else → `UNMODELLED`.

**Partition certificate.** Every run checks it. The union of all classes and named regions must symbolically equal `D_canon`, and per-length string counts up to length 12 must add up exactly, which proves the classes are disjoint. Witnesses are shortest-first, with byte-order tie breaks.

**Limits.** Deterministic limits apply: 250,000 product states per host, 5,000 classes per run. Exhausting a limit yields `UNMODELLED(LIMIT)`, never a proof.

### I5 — Forwarded paths as fixed-offset marked suffixes

Every supported rewrite lowers to a finite list of cases `(R_k, f_k)`. `R_k` is regular, and `f_k` is either `CONST(P)` or `SPLICE(P, i)`, meaning output = `P · x[i..]` for a fixed offset `i`.

- Identity is `SPLICE("", 0)`.
- `ReplaceFullPath` is `CONST`.
- `ReplacePrefixMatch` becomes the cases of the pinned slash-joining table, verified by fixtures.
- A terminal capture has the form `^G(.*)$` with substitution `P` followed by exactly that capture. The ingress-nginx form is `rewrite-target` with `$n`; the Envoy Gateway form is `ReplaceRegexMatch` with `\n`. It yields one case per length `k` in the length set of `G`, which must be finite: at most 16 lengths, each at most 64 bytes. The case region is `R_k = {x : x[..k] ∈ L(G)}`.

**Ambiguity.** If any two cases' regions overlap inside a class, that whole class's forwarded path is `UNMODELLED(AMBIGUOUS_CAPTURE)`, reported with the shortest ambiguous witness. Backend and response are still compared. RouteDiff never assumes greediness and does not carve sub-classes in M1. Example: `^/app/?(.*)$`.

**Equality.**

- `SPLICE(P,i)` vs `SPLICE(Q,j)`: equal iff `|P| − i = |Q| − j` and, when `i ≥ j`, `Q` is a prefix of `P` and `x` carries the literal `P[|Q|..]` at offset `j`. The case `j > i` is symmetric.
- `CONST` vs `SPLICE` and `CONST` vs `CONST` reduce the same way.
- Every resulting equality language is regular. Subtracting it gives the exact diverging region and its shortest witness.
- Redirect `Location` values are compared structurally: scheme, host and status, plus the path through this same solver.

**Leftmost-zero lemma.** ingress-nginx renders `rewrite-target` as an unanchored, case-insensitive `rewrite` inside an anchored `~*` location with the same pattern `R`. If a location's winning region `W` satisfies `W ⊆ L(^R)`, the leftmost match of unanchored `R` starts at offset 0 for every `x ∈ W`, so the rewrite equals anchored `^R` on `W`. RouteDiff applies the lemma only after checking `W ⊆ L(^R)` symbolically; otherwise the forwarded path is `UNMODELLED`. The lemma is property-tested.

**Unsupported in M1, so `UNMODELLED` forwarded path:** interior, multiple or reordered captures; unanchored Envoy Gateway substitutions; `G` with an unbounded length set.

### I6 — Real-proxy harness

After provisioning, everything runs on one Docker `--internal` network per run. There are no published ports, and containers have no default route. Pinned tools and the static `routediff` binary run from a locally built `FROM scratch` tools image.

1. **Control plane.** etcd and kube-apiserver containers only: static token, AlwaysAllow, per-run keys generated locally. There is no kubelet, no controller-manager and no kind.
2. **ingress-nginx.** Runs the pinned controller container, which is the real OpenResty with the Lua balancer. The harness seeds every object the controller requires and asserts that list at startup:
   - namespace, the controller's own Pod record and IngressClass;
   - Services, with EndpointSlices that map each referenced `Service:port` to a unique port on the echo container;
   - run-generated TLS Secrets for hosts with `tls:`.
3. **Envoy Gateway.** The pinned `egctl x translate` renders the NEW inputs to xDS. The harness serves those xDS resources to pinned Envoy as file-based xDS.
   - It changes only config-source pointers and, if the translator cannot take synthetic EndpointSlices, only `ClusterLoadAssignment` endpoint addresses.
   - **Fidelity check:** Envoy `/config_dump` must equal the translator output except for those fields. Any other difference is `MODEL BUG` before the first probe.
4. **Normalization settings.** The Envoy HCM path-normalization fields and nginx `merge_slashes` must equal the `runtime.lock` expectations. Drift is `MODEL BUG`.
5. **Echo.** `routediff echo` reports, per port, the backend identity and the raw request-target bytes it received.
6. **Probe client.** `routediff probe` sends raw HTTP/1.1 over TCP with keep-alive and no client-side normalization. It records status, `Location`, echo identity and upstream target bytes.
7. **Convergence.** Every applied configuration includes a sentinel host `g<n>.routediff.invalid`, outside the declared hosts, routed to a generation-specific echo port. No evidence is recorded until both proxies answer generation `n`. A timeout is `STALE CONFIG` (exit 3).
8. **One session.** One warm harness session serves initial verification and every experiment. Teardown always runs.

### I7 — Probes

Each class receives up to 12 deduplicated, deterministic probes:

- the representative (shortest member);
- a case flip of the first letter;
- the trailing slash added or removed;
- `x` and `/x` appended;
- for rewrite classes, the empty capture;
- each host rule's literal prefix `p`, `p/` and `px`.

Every probe inside `D_canon` is predicted by its own class. Each host also receives up to 6 exclusion probes, which are observations only: `//`, `%2F`, `/./`, `/../`, `%41`, `?q=1`.

Inside `D_canon`, any observation that differs from its own side's prediction is `MODEL BUG`. Every `DIVERGED` witness must reproduce on both proxies.

### I8 — Explanation by intervention

For each `DIVERGED` class, RouteDiff compares the dependency sets of the first differing component on each side.

- **`CAUSE DIRECT`.** The dependencies are only the two winning rules and their own resources' modelled fields. Both spans are reported and no experiment is run.
- **Cross-manifest contributor present.** The closed M1 catalog has one entry: `ABLATE_ANNOTATION(resource, key)`. The resource must not be the target rule's own, and the key must be MODELLED. Candidates are tried in span order, at most `--max-experiments` per run (default 3).
  1. The model re-runs first.
  2. If the model predicts the difference disappears without vacuity, the ephemeral copy is applied to the harness.
  3. The harness waits for the sentinel, then replays the witness and the non-vacuity probes.
- **Non-vacuity.** The edit removes no rule, host or backend. The target rule still wins its own representative. Every `EQUIVALENT` class previously served by the target rule stays `EQUIVALENT`.
- **`CONFIRMED`** requires real replay to eliminate the difference *and* non-vacuity to hold on the real proxies. The report records:
  - the exact edit;
  - before-and-after decisions;
  - a scope of `ELIMINATES_CLASS`, `REDUCES_CLASS` (with the remaining witness) or `WITNESS_ONLY`;
  - collateral class changes.
- **Otherwise `CAUSE UNCONFIRMED`**, with the candidates listed. In model-only runs the label is `CAUSE PREDICTED`.

User files are never modified.

### I9 — Verdicts that cannot be overstated

Verdicts apply per class and per component.

| Verdict | Required evidence |
|---|---|
| `EQUIVALENT · PROBED` | Symbolic equality of all components over the class; every mandatory probe matched predictions on both real proxies; fidelity and sentinel checks passed |
| `EQUIVALENT · MODEL-ONLY` | Symbolic equality; no runtime evidence |
| `DIVERGED · REPRODUCED` | A concrete witness and both predictions, each observed as predicted |
| `DIVERGED · PREDICTED` | As above, without runtime evidence |
| `UNMODELLED` | A named construct, ambiguity, order dependence or exhausted limit |
| `REJECTED` | Invalid under the pinned dialect, cross-checked against the translator |
| `MODEL BUG` | Prediction ≠ observation, fidelity failure or stale configuration |
| `PROVED EQUIVALENT` | Reserved for M2's independent translation validation. M1 has no code path that constructs it |

`PROBED` means the model proved equality over `D_canon` and the implementations agreed on the probes. It does not prove the implementations agree everywhere, and every report says so. Sampling can refute equality but never establish it.

**Exit codes**, in precedence order 3 > 1 > 2 > 0:

- `0` — every class `EQUIVALENT · PROBED`, with no `UNMODELLED`, `ORDER-DEPENDENT` or `REJECTED` region;
- `1` — any `DIVERGED`;
- `2` — incomplete: `UNMODELLED`, `REJECTED`, `MODEL-ONLY` or a limit;
- `3` — `MODEL BUG`, harness or internal failure;
- `64` — input or usage error, raised before analysis.

## Determinism, performance and privacy

- **Determinism.** Canonical ordering applies throughout: resources, rules, classes, witnesses and JSON keys. Class IDs hash `(host, old rule, new rule, refinement)`. Wall-clock data goes only to `timings.json`, so reports are byte-stable across runs and input reorderings.
- **Budgets.**
  - The model-only demo finishes in ≤ 5 s.
  - The verified demo, with the pack already loaded, finishes in ≤ 120 s on stock `ubuntu-latest`, with a target of 60 s. That run includes harness start, all probes and the confirmed experiment.
  - Pack provisioning is timed and reported separately. Setup cost is never hidden behind a verified label.
- **Privacy.**
  - There is no telemetry, and all outputs stay in `--out`.
  - Backends named in manifests are never contacted, and snippets and external auth hooks are never executed.
  - Public fixtures use synthetic `.test` and `.invalid` resources and public components only. User manifests, findings and evidence bundles are never committed.

## Non-goals

- Manifest conversion, automatic remediation, or deciding which behavior the operator intended.
- Live-cluster discovery, production traffic, remote testing or telemetry.
- General PCRE execution, arbitrary rewrite programs or transducer composition in M1.
- Application-response equivalence, TLS-terminated routing, authentication, rate limits, retries, timeouts, stickiness, or weighted canary parity. These are inventoried, not modelled.
- Other controllers, IAM, RBAC, NetworkPolicy or unrelated infrastructure.
- Offensive tooling, blockchain, CTF material, radio transmission, non-public defense material or personal employment information.

## M1 Verification & Demo Contract

### Runnable demo (Ubuntu CI, no secrets, no external services at test time)

```bash
cargo build --release --locked --target x86_64-unknown-linux-musl
scripts/demo.sh
```

`scripts/demo.sh` fails on any deviation. It runs these steps:

1. `routediff pack verify`. If that fails, `routediff pack fetch` runs; this is the only step with network access, and only on a CI cache miss.
2. `routediff diff fixtures/demo/old fixtures/demo/new --model-only --out out/model` → exit 1. `report.json` must be byte-equal to `fixtures/demo/golden/model.json`.
3. `routediff diff fixtures/demo/old fixtures/demo/new --out out/verified` → exit 1. Requirements:
   - `report.txt` and `report.json` are byte-equal to the goldens;
   - there is no `MODEL BUG`;
   - `/CART` is `CONFIRMED · ELIMINATES_CLASS`.
4. `routediff replay --old fixtures/demo/old --new fixtures/demo/new out/verified/witnesses.json` in a fresh harness session → exit 1, with every witness reproduced.
5. `out/verified/timings.json` total ≤ 120 s.
6. `git diff --exit-code fixtures/` shows the inputs untouched.

### CI layout

| Job | Network | Runs |
|---|---|---|
| `check` | Crate fetch only | fmt, `clippy -D warnings`, unit, property and golden model tests, model-only demo (≤ 5 s) |
| `runtime` (from PR5) | Provisioning step only | Pack cache restore (key = SHA-256 of `runtime.lock`) or fetch → isolation check → harness tests → fault matrix → `scripts/demo.sh` |

Actions are pinned by commit SHA, with `permissions: contents: read`, no secrets and no `pull_request_target`. Isolation is asserted from `docker network inspect` (`Internal: true`) and the absence of a default route inside the probe container. No outbound connection is ever attempted to prove it.

### Real-path tests

| ID | PR | Pass criterion |
|---|---|---|
| T-INV | 1 | Inventory is byte-identical across 20 seeded file and document shuffles and identical duplicates. Conflicts and mixed dialects exit 64 with both spans |
| T-SPAN | 1 | Every rule, finding and annotation cites the file and line of the exact YAML node |
| T-SMOKE | 1 | Under `--network none`, the pinned `egctl` emits a regex rewrite for the `//` fixture; the pinned images report their locked versions |
| T-PART | 2 | A brute-force reference over `{/,a,p,A,x,.}` up to length 7 agrees on winners, ties and no-match for 200 seeded router pairs. The certificate passes on every fixture |
| T-RE | 2 | Lookaround, backreference, possessive and atomic constructs → `REJECTED` (NEW) or `UNMODELLED` (OLD), with spans |
| T-COMP | 3 | Every `CANON` row of `fixtures/**/expected.tsv` matches the model. The `/CART` dependency set names `promo.yaml:8` |
| T-RW | 4 | The solver equals brute force for all generated template pairs on every string up to length 7. Ambiguous fixtures never compare equal. The leftmost-zero property holds |
| T-EXIT | 4 | The full precedence matrix of exit codes passes |
| T-WIRE | 4 | Loopback echo and probe carry `/a/../b`, `//x` and `%2F` byte-for-byte |
| R-TABLE | 5 | Every expected-table row replays exactly on both real proxies: status, `Location`, backend identity, upstream bytes. `EXCLUDED` rows are compared to recorded observations |
| R-INERT | 5 | Renders are byte-identical with and without inert metadata. Probe observations are identical with and without each contract-inert key |
| R-RE2X | 5 | Every `REJECTED` rule is absent from or unaccepted by the translator output |
| R-CAUSE | 6 | `/CART` is confirmed. The E20 vacuous candidate is rejected |
| R-DEMO | 6 | `scripts/demo.sh` passes |

Rows tagged `IMPL` in the expected tables cover implementation-specific behavior. They are authored from documentation and must be confirmed by observation in PR5. A row may change only together with the recorded real-proxy observation and a support-matrix note. An expectation is never weakened just to restore a passing build.

### Edge-case corpus (`fixtures/edge/`)

| Case | Scenario | Required outcome |
|---|---|---|
| E01 | Sibling `rewrite-target` makes the host regex-mode (`/CART`, `/cartx`) | `DIVERGED`, cause `CONFIRMED` |
| E02 | `/app` regex prefix vs segment-aware `PathPrefix` (`/apple`) | `DIVERGED`, `DIRECT` |
| E03 | `/app`, `/app/`, Exact vs Prefix on both sides | Correct class boundaries |
| E04 | `rewrite-target /$2` vs `ReplaceRegexMatch` with a slash-bearing capture | Forwarded path `/` vs `//` |
| E05 | Empty capture (`/api` → `/` on both) | `EQUIVALENT` |
| E06 | `ReplacePrefixMatch` slash table (`/` and non-slash replacements) | Matches pinned observations |
| E07 | `^/app/?(.*)$` | Forwarded path `UNMODELLED`; backend still compared |
| E08 | RE2-invalid lookahead | `REJECTED`, cross-checked |
| E09 | PCRE-only construct on OLD | `UNMODELLED` |
| E10 | `configuration-snippet` vs `server-snippet` | Location-scoped vs host-wide taint; stripped before render |
| E11 | cert-manager, helm, argocd, external-dns metadata | No taint; renders byte-identical |
| E12 | `proxy-body-size` | Listed as contract-inert; no taint |
| E13 | TLS host with Gateway `RequestRedirect` 308, and a TLS host without one | `EQUIVALENT` redirect; `DIVERGED` response |
| E14 | Equal-precedence HTTPRoute tie, differing and identical backends | `ORDER-DEPENDENT` only where decisions differ |
| E15 | Duplicate path across two Ingresses | `ORDER-DEPENDENT` on OLD |
| E16 | Hostless HTTPRoute vs hostname-specific routes | `IMPL` row, confirmed by observation |
| E17 | Named and numeric Service ports | Identical backend identity |
| E18 | No match on both sides; on one side | `EQUIVALENT` 404; `DIVERGED` |
| E19 | Non-regex host, `/CART` | Case-sensitive on both sides; `EQUIVALENT` |
| E20 | Sibling `use-regex` that the target rule's own regex path depends on | Ablation rejected as vacuous |
| E21 | `//`, `%2F`, `/./`, `/../`, `%41`, `?q=1` | Observations only |
| E22 | Unknown `nginx.ingress.kubernetes.io/*` key | Host-wide taint |

### Fault and mutation matrix

Mutations are compile-time `mutation-*` cargo features. They are never present in release builds; `routediff --build-info` must list none.

| ID | Injected fault | Must fail at | Required result |
|---|---|---|---|
| M-CASEFOLD | Ingress compiler drops host-wide regex mode | Replay of the case-flip probe | Exit 3, naming `/CART` |
| M-SEGMENT | `PathPrefix` treated as a raw string prefix | Replay | Exit 3, naming `/apple` |
| M-OFFSET | Terminal-capture offset +1 | Forwarded-path replay | Exit 3 |
| M-FIDELITY | xDS binding alters one route's rewrite | `/config_dump` fidelity | Exit 3 with zero probes sent |
| M-STALE | Experiment skips applying the edited Ingress | Sentinel | Exit 3 `STALE CONFIG`; no evidence recorded |
| M-RE2 | Validator accepts lookahead | Translator cross-check | Exit 3 |
| F-NOPACK | Pack absent or tampered | `pack verify` | `MODEL-ONLY`; exit 2 on an equivalent fixture; zero `PROBED` or `REPRODUCED` labels |
| F-LIMIT | State cap set to 64 | Partition | `UNMODELLED(LIMIT)`; never `EQUIVALENT` |

No fault may produce exit 0, or exit 1 through an accidental proof.

## M1 delivery plan: six PRs

**Line cap.** Each PR adds fewer than 400 non-test lines, as measured by `scripts/loc-delta.sh`: added non-blank, non-comment lines under `src/`, excluding `src/**/tests.rs`. Fixtures, docs, tests and CI files are not counted.

**Overflow rule.** If a slice would exceed the cap, the next item on this list moves to M2 and the PR records it. There is never a seventh PR and never an over-cap merge:

1. `routediff replay`; CI still replays exported witnesses through the test harness;
2. Gateway `RequestRedirect` support, which falls back to `UNMODELLED`;
3. `ssl-redirect` modelling, which falls back to `UNMODELLED(tls-redirect)` on affected locations.

Nothing else is deferrable without owner approval.

**One-time PR1 split exception (owner-approved).** Under a one-time exception to the six-PR limit, PR1 is delivered as five ordered slices (`1a-i-a` → `1a-i-b` → `1a-ii` → `1b` → `1c`). Each PR1 slice must still add fewer than 400 non-test `src/` lines as measured by `scripts/loc-delta.sh`, with no 800-total-line cap and nothing deferred from PR1's scope or merge gate. If any PR1 slice still measures `>= 400` non-test `src/` lines, it may be split further via `foreman:split` without a new ruling. PR2–PR6 keep their original scope, `< 400` non-test `src/` line cap, overflow rule and merge gates unchanged.

| PR | Deliverable | Merge gate |
|---|---|---|
| 1 | CLI skeleton (`inventory`, `pack fetch/verify`), YAML spans, resource graph, selection, influence classes, `runtime.lock` with resolved digests, frozen fixtures and expected tables, `check` and `pack-smoke` CI, `loc-delta.sh` | T-INV, T-SPAN, T-SMOKE; a tampered digest fails closed |
| 2 | Regex front ends, DFA tables, product and difference operations, shortlex witnesses, `D_canon/v1`, tie-group partition, certificate, limits | T-PART, T-RE, F-LIMIT |
| 3 | ingress-nginx and Envoy Gateway compilers with dependency sets; `docs/support-matrix.md` | T-COMP; M-CASEFOLD and M-SEGMENT flip exactly the expected rows |
| 4 | Marked-suffix solver, leftmost-zero check, ambiguity detection, component verdicts, `DIRECT` and candidate causes, JSON report, `witnesses.json`, exit codes, `echo` and `probe` | T-RW, T-EXIT, T-WIRE; model-only demo byte-stable and ≤ 5 s |
| 5 | Isolated harness: network, tools image, control plane, ingress-nginx seeding, `egctl` → file-based xDS Envoy, fidelity, normalization assertions, sentinel | R-TABLE, R-INERT, R-RE2X, M-FIDELITY, M-STALE, M-RE2, isolation check |
| 6 | Probe matrix, evidence ladder, `ABLATE_ANNOTATION` with non-vacuity, `routediff replay`, text report, `timings.json`, `scripts/demo.sh` | R-CAUSE, R-DEMO, M-CASEFOLD, M-SEGMENT, M-OFFSET, F-NOPACK |

M1 ships only when all six gates pass. Earlier PRs may expose explicitly incomplete capabilities. They can never emit a tier above what their evidence supports. No step requires the owner to run anything.

## Roadmap

**M2 — Proof-grade verification and real inputs**

- Independent nginx.conf and Envoy xDS decoders that share only the automata engine.
- Per-side symbolic translation validation over `D_canon`. This unlocks `PROVED EQUIVALENT` and catches the case-folding and segment mutations before replay. A paired mutation, the same wrong rewrite in both compiler and decoder, must still be caught by replay.
- Git inputs: `<rev>:<path>` through the git CLI, and `A..B` with dialect auto-detection.
- More intervention types: shadowing-rule ablation and pathType switch.
- Greedy-capture semantics with an independent oracle, and sub-class ambiguity carving.
- Whole-input-digest render cache.
- A coverage report from synthetic and owner-local migrations, kept local only.

**M3 — Permanent routing CI check**

- HTTPRoute revision-to-revision review and SARIF output.
- Accept-lists scoped to witness and configuration identity, each requiring a reason and an expiry. Accepted differences stay visible and never become equivalence.
- Incremental host-level verification.
- Normalization coverage beyond `D_canon` where measured value justifies it.

## Autonomous quality bar

- **No mocks in the verification chain.** Unit tests build small real automata and graphs. Integration and release gates use only the pinned controllers, translator and proxies. No substitute renderer, stub proxy or normalizing HTTP client may satisfy them.
- Independent bounded reference evaluators back the partition, precedence, marker uniqueness, rewrite equality and shortest witnesses.
- Every fault fails at its intended layer without an accidental proof.
- Reports are compared byte-for-byte across repeated and reordered runs. Exported witnesses replay from a clean session. The timing budget is enforced.
- A claimed witness that does not reproduce is a release-blocking model defect. The smallest synthetic reproducer is kept as a fixture.
- **Release criterion for M1.** A reviewer can reproduce every reported changed request on the real proxies, inspect both decisions, and verify a confirmed cause without trusting RouteDiff's manifest compiler. Equivalence claims at that same standard arrive with M2's translation validation.

## Publication and safety rules

- Never put a suspected vulnerability in any issue, PR, commit message, branch name, fixture or other public artifact. This applies to RouteDiff's dependencies and to any configuration it analyzes. Record it locally and tell the owner privately.
- Run only open-source components, on local isolated installs. Never test live sites or systems the owner does not own.
- No personal, employment or employer information anywhere in the repository.
- Fixtures stay synthetic. User inputs, reports and evidence bundles stay on the user's machine.
