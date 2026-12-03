# Network terminology (Cardano / oBPF)

Living note so client and backend agents use the same words the node
network developers use. Do not collapse these axes into one vague
"direction" label.

Source quote from a node network developer (keep as hard rule):

> Inbound/outbound are for bearer establishment, upstream/downstream are
> for bearer usage. These are not the same and must have proper names.

Canonical reading (terminology focus):

- [Cardano Blueprint – Network](https://cardano-scaling.github.io/cardano-blueprint/network/index.html)
- [Blueprint mini-protocols](https://cardano-scaling.github.io/cardano-blueprint/network/mini-protocols.html)
- [Blueprint repo](https://github.com/cardano-scaling/cardano-blueprint)
- Operator wording (inbound/outbound legs, upstream peers):
  [Topology / P2P](https://developers.cardano.org/docs/get-started/infrastructure/node/topology/)
- Usage axis (upstream/downstream peers, block/tx flow):
  [Caught-up node tasks](https://ouroboros-consensus.cardano.intersectmbo.org/docs/explanations/node_tasks/)
- Governors / temperatures:
  [P2P networking](https://docs.cardano.org/about-cardano/explore-more/cardano-network/p2p-networking)

## Decisions (2026-11-20)

1. **Inbound / outbound** name **bearer establishment** only: who opened
   the TCP (or unix) bearer. We dialed = outbound leg. They dialed /
   we accepted = inbound leg. Same TCP can carry both legs (duplex).
2. **Upstream / downstream** name **bearer usage** only: diffusion role
   on that connection. Upstream peer = peer we pull headers/blocks from
   (blocks flow toward us). Downstream peer = peer that pulls from us
   (we serve; txs often flow the other way).
3. **Do not** use inbound/outbound when we mean upstream/downstream, and
   the reverse. Mixing them in field names, docs, API schemas, or logs
   is a bug.
4. Prefer Cardano Blueprint / network-stack names over inventing oBPF
   synonyms. If we need a product alias, keep an explicit alias table.
5. Related terms that are also not interchangeable:

| Term | Axis | Meaning |
|------|------|---------|
| bearer | transport | underlying connection the mux sits on |
| initiator / responder | mini-protocol | who has agency first on that protocol |
| outbound / inbound governor | connection mgmt | who drives our dial vs accepted side |
| cold / warm / hot | temperature | how heavily that peer/leg is used |
| we_dialed | establishment | oBPF bool: we initiated the TCP |

6. Today oBPF peer submit fields (`direction`, `we_dialed`, inbound vs
   outbound temperature tracks) are on the **establishment** axis.
   Treat them as inbound/outbound (or dialer evidence), not as
   upstream/downstream. If we later report diffusion role, add separate
   fields named upstream/downstream (or document a clear mapping).

## Quick map for agents

```text
Bearer establishment     Bearer usage (diffusion)
---------------------    ------------------------
inbound  (they dialed)   downstream (they fetch from us)
outbound (we dialed)     upstream   (we fetch from them)
```

Usual case: our outbound leg to a peer makes that peer upstream for
ChainSync/BlockFetch client. Duplex and initiator-only modes break any
1:1 assumption, so keep the two axes separate in code and prose.

## Where this applies

- Client: `docs/peers.md`, peer tracker, peerevent payload, Amaru mapping
- Backend: `PeerDirection`, peerevent ingest, any graph/UI wording
- Briefings under `input/` and handoffs to node teams
