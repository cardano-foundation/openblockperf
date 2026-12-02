"""Amaru (Rust node) JSON log → peer sessions + blocksamples.

Match key is ``fields.message`` (plus ``target`` when needed).
See docs/amaru-log-parsing.md and input/openblockperf-client-briefing_from-amaru.md.

Blocksamples (amaru::blockperf, always DEBUG after Amaru #1683):
  header.announced → DownloadedHeaderEvent
  block.requested  → SendFetchRequestEvent (one per peer in ``peers``)
  block.received   → CompletedBlockFetchEvent
  block.adopted    → AddedToCurrentChainEvent (or SwitchedToAFork if tip.adopt said so)

Peering: open / local_use temperature / close / node generation (subset of Haskell).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime
from enum import Enum
from ipaddress import ip_address
from typing import Any

from openblockperf.logging import logger
from openblockperf.models.events import (
    AddedToCurrentChainEvent,
    BlockSampleEvent,
    CompletedBlockFetchEvent,
    DownloadedHeaderEvent,
    SendFetchRequestEvent,
    SwitchedToAForkEvent,
)
from openblockperf.models.peer import CloseReason, PeerState
from openblockperf.peer_tracker import PeerReport, PeerTracker

# ---------------------------------------------------------------------------
# Peer session message names (accept dotted legacy + short post-#1683 forms)
# ---------------------------------------------------------------------------

MSG_HANDSHAKE = "manager.peer.handshake_completed"
MSG_HANDSHAKE_SHORT = "handshake_completed"
MSG_LOCAL_USE_APPLIED = "manager.peer.local_use_applied"
MSG_LOCAL_USE_APPLIED_SHORT = "local_use_applied"
MSG_SET_LOCAL_USE = "manager.peer.set_local_use"
MSG_SET_LOCAL_USE_SHORT = "set_local_use"
MSG_CONNECT = "manager.peer.connect"
MSG_CONNECT_SHORT = "connect"
MSG_CONNECTED = "manager.peer.connected"
MSG_CONNECTED_SHORT = "connected"
MSG_DIED_HANDLED = "manager.peer.connection_died_handled"
MSG_DIED_HANDLED_SHORT = "connection_died_handled"
MSG_CHILD_DIED = "connection.child_died"
MSG_CHILD_DIED_SHORT = "child_died"
MSG_DEMOTED = "peer_selection.peer.demoted"
MSG_DEMOTED_SHORT = "peer.demoted"
MSG_LISTEN = "manager.listen.started"
MSG_LISTEN_SHORT = "listen.started"
MSG_CONNECT_INITIAL = "peer_selection.connect_initial"
MSG_CONNECT_INITIAL_SHORT = "connect_initial"
MSG_SHUTDOWN = "shutdown"
MSG_NODE_RUN = "run"

_PEER_MESSAGES = frozenset(
    {
        MSG_HANDSHAKE,
        MSG_HANDSHAKE_SHORT,
        MSG_LOCAL_USE_APPLIED,
        MSG_LOCAL_USE_APPLIED_SHORT,
        MSG_SET_LOCAL_USE,
        MSG_SET_LOCAL_USE_SHORT,
        MSG_CONNECT,
        MSG_CONNECT_SHORT,
        MSG_CONNECTED,
        MSG_CONNECTED_SHORT,
        MSG_DIED_HANDLED,
        MSG_DIED_HANDLED_SHORT,
        MSG_CHILD_DIED,
        MSG_CHILD_DIED_SHORT,
        MSG_DEMOTED,
        MSG_DEMOTED_SHORT,
        MSG_LISTEN,
        MSG_LISTEN_SHORT,
        MSG_CONNECT_INITIAL,
        MSG_CONNECT_INITIAL_SHORT,
        MSG_SHUTDOWN,
        MSG_NODE_RUN,
    }
)

_HANDSHAKE_MSGS = frozenset({MSG_HANDSHAKE, MSG_HANDSHAKE_SHORT})
_LOCAL_USE_APPLIED_MSGS = frozenset({MSG_LOCAL_USE_APPLIED, MSG_LOCAL_USE_APPLIED_SHORT})
_SET_LOCAL_USE_MSGS = frozenset({MSG_SET_LOCAL_USE, MSG_SET_LOCAL_USE_SHORT})
_CONNECT_MSGS = frozenset({MSG_CONNECT, MSG_CONNECT_SHORT, MSG_CONNECTED, MSG_CONNECTED_SHORT})
_DIED_HANDLED_MSGS = frozenset({MSG_DIED_HANDLED, MSG_DIED_HANDLED_SHORT})
_CHILD_DIED_MSGS = frozenset({MSG_CHILD_DIED, MSG_CHILD_DIED_SHORT})
_DEMOTED_MSGS = frozenset({MSG_DEMOTED, MSG_DEMOTED_SHORT})
_LISTEN_MSGS = frozenset({MSG_LISTEN, MSG_LISTEN_SHORT})
_CONNECT_INITIAL_MSGS = frozenset({MSG_CONNECT_INITIAL, MSG_CONNECT_INITIAL_SHORT})

# ---------------------------------------------------------------------------
# Blocksample (amaru::blockperf)
# ---------------------------------------------------------------------------

MSG_HEADER_ANNOUNCED = "header.announced"
MSG_BLOCK_REQUESTED = "block.requested"
MSG_BLOCK_RECEIVED = "block.received"
MSG_BLOCK_ADOPTED = "block.adopted"
MSG_TIP_ADOPT = "tip.adopt"

_BLOCK_MESSAGES = frozenset(
    {
        MSG_HEADER_ANNOUNCED,
        MSG_BLOCK_REQUESTED,
        MSG_BLOCK_RECEIVED,
        MSG_BLOCK_ADOPTED,
        MSG_TIP_ADOPT,
    }
)


class AmaruActionKind(Enum):
    IGNORE = "ignore"
    NODE_START = "node_start"
    NODE_STOP = "node_stop"
    LISTEN = "listen"
    DIAL_HINT = "dial_hint"
    OPEN = "open"
    TEMPERATURE = "temperature"
    CLOSE = "close"


@dataclass(frozen=True)
class AmaruPeerAction:
    """One normalized peer step from an Amaru log line."""

    kind: AmaruActionKind
    at: datetime
    ns: str  # fields.message (audit / last_ns)
    remote_addr: str | None = None
    remote_port: int | None = None
    conn_id: int | None = None
    local_use: str | None = None
    role: str | None = None  # initiator | responder
    child: str | None = None  # Mux | Handshake | ChainSync | ...
    listen_addr: str | None = None
    listen_port: int | None = None
    we_dialed_hint: bool = False
    demoted: bool = False
    n2n_version: int | None = None
    diffusion_mode: str | None = None
    peer_sharing: str | None = None
    close_outcome: str | None = None  # peer_removed | kept_for_*


def is_amaru_message(message: dict[str, Any]) -> bool:
    """True when the dict looks like Amaru JSON tracing (not cardano-tracer ns)."""
    if "ns" in message:
        return False
    fields = message.get("fields")
    return isinstance(fields, dict) and isinstance(fields.get("message"), str)


def parse_peer_hostport(peer: str) -> tuple[str, int]:
    """Parse ``ip:port`` or ``[ipv6]:port`` into address + port."""
    peer = peer.strip()
    if peer.startswith("["):
        end = peer.rfind("]")
        if end < 0 or end + 1 >= len(peer) or peer[end + 1] != ":":
            raise ValueError(f"Invalid IPv6 peer string: {peer!r}")
        addr = peer[1:end]
        port = int(peer[end + 2 :])
    else:
        if ":" not in peer:
            raise ValueError(f"Invalid peer string (no port): {peer!r}")
        addr, port_s = peer.rsplit(":", 1)
        port = int(port_s)
    ip_address(addr)  # validate
    return addr, port


def _normalize_local_use(value: str | None) -> str | None:
    if value is None:
        return None
    return value.strip().lower()


def _parse_at(message: dict[str, Any], msg: str) -> datetime:
    ts = message.get("timestamp")
    if not isinstance(ts, str):
        raise ValueError(f"Amaru line missing timestamp: {msg}")
    return datetime.fromisoformat(ts.replace("Z", "+00:00"))


def _optional_int(value: Any) -> int | None:
    if value is None:
        return None
    try:
        return int(value)
    except (TypeError, ValueError):
        return None


def _connection_id(local_addr: str, local_port: int, remote_addr: str, remote_port: int) -> str:
    return f"{local_addr}:{local_port} {remote_addr}:{remote_port}"


def _map_diffusion_mode(initiator_only: Any) -> str | None:
    if initiator_only is None:
        return None
    if isinstance(initiator_only, bool):
        return "initiator-only" if initiator_only else "initiator-and-responder"
    s = str(initiator_only).strip().lower()
    if s in ("true", "1", "yes"):
        return "initiator-only"
    if s in ("false", "0", "no"):
        return "initiator-and-responder"
    return None


def _map_peer_sharing(value: Any) -> str | None:
    if value is None:
        return None
    s = str(value).strip()
    if not s:
        return None
    # Keep Enabled / Disabled (or pass through as-is).
    return s


# ---------------------------------------------------------------------------
# Blocksample parsing → existing BlockSampleEvent types
# ---------------------------------------------------------------------------


def parse_amaru_block_events(
    message: dict[str, Any],
    *,
    local_addr: str = "0.0.0.0",
    local_port: int = 0,
    fork_hashes: set[str] | None = None,
) -> list[BlockSampleEvent] | None:
    """Convert one Amaru blockperf / tip.adopt line into BlockSampleEvent(s).

    Returns ``None`` if the line is not a blocksample signal.
    Returns an empty list for recognized side-effect-only lines (``tip.adopt``).
    ``fork_hashes`` is updated when ``tip.adopt`` has ``adopt_kind=fork_switch``.
    """
    if not is_amaru_message(message):
        return None
    fields: dict[str, Any] = message["fields"]
    msg = fields.get("message")
    if msg not in _BLOCK_MESSAGES:
        return None

    # BaseEvent.at validator expects an ISO string (not a datetime instance).
    at_raw = message.get("timestamp")
    if not isinstance(at_raw, str):
        raise ValueError(f"Amaru line missing timestamp: {msg}")
    host = str(message.get("host") or "amaru")
    header_hash = fields.get("header_hash")
    if not isinstance(header_hash, str) or not header_hash:
        # tip.adopt / block lines always carry header_hash in the new schema
        logger.warning("Amaru block line missing header_hash", message=msg)
        return []

    if msg == MSG_TIP_ADOPT:
        kind = str(fields.get("adopt_kind") or "").strip().lower()
        if fork_hashes is not None and kind == "fork_switch":
            fork_hashes.add(header_hash)
        return []

    if msg == MSG_HEADER_ANNOUNCED:
        peer = fields.get("peer")
        if not isinstance(peer, str) or not peer:
            return []
        try:
            remote_addr, remote_port = parse_peer_hostport(peer)
        except ValueError as e:
            logger.warning("Amaru header peer parse failed", peer=peer, error=str(e))
            return []
        slot = _optional_int(fields.get("slot"))
        block_height = _optional_int(fields.get("block_height"))
        if slot is None or block_height is None:
            logger.warning("Amaru header.announced missing slot/height", hash=header_hash[:12])
            return []
        return [
            DownloadedHeaderEvent.model_validate(
                {
                    "at": at_raw,
                    "ns": f"amaru::blockperf.{msg}",
                    "host": host,
                    "data": {
                        "block": header_hash,
                        "blockNo": block_height,
                        "kind": "DownloadedHeader",
                        "peer": {
                            "connectionId": _connection_id(
                                local_addr, local_port, remote_addr, remote_port
                            )
                        },
                        "slot": slot,
                    },
                }
            )
        ]

    if msg == MSG_BLOCK_REQUESTED:
        peers_raw = fields.get("peers")
        if not isinstance(peers_raw, str) or not peers_raw.strip():
            return []
        events: list[BlockSampleEvent] = []
        for part in peers_raw.split(","):
            part = part.strip()
            if not part:
                continue
            try:
                remote_addr, remote_port = parse_peer_hostport(part)
            except ValueError as e:
                logger.warning("Amaru requested peer parse failed", peer=part, error=str(e))
                continue
            events.append(
                SendFetchRequestEvent.model_validate(
                    {
                        "at": at_raw,
                        "ns": f"amaru::blockperf.{msg}",
                        "host": host,
                        "data": {
                            "head": header_hash,
                            "kind": "SendFetchRequest",
                            "length": 1,
                            "peer": {
                                "connectionId": _connection_id(
                                    local_addr, local_port, remote_addr, remote_port
                                )
                            },
                        },
                    }
                )
            )
        return events

    if msg == MSG_BLOCK_RECEIVED:
        peer = fields.get("peer")
        if not isinstance(peer, str) or not peer:
            return []
        try:
            remote_addr, remote_port = parse_peer_hostport(peer)
        except ValueError as e:
            logger.warning("Amaru received peer parse failed", peer=peer, error=str(e))
            return []
        size = _optional_int(fields.get("size"))
        if size is None:
            logger.warning("Amaru block.received missing size", hash=header_hash[:12])
            return []
        delay_ms = _optional_int(fields.get("fetch_latency_ms"))
        delay = (delay_ms / 1000.0) if delay_ms is not None else 0.0
        return [
            CompletedBlockFetchEvent.model_validate(
                {
                    "at": at_raw,
                    "ns": f"amaru::blockperf.{msg}",
                    "host": host,
                    "data": {
                        "block": header_hash,
                        "delay": delay,
                        "kind": "CompletedBlockFetch",
                        "size": size,
                        "peer": {
                            "connectionId": _connection_id(
                                local_addr, local_port, remote_addr, remote_port
                            )
                        },
                    },
                }
            )
        ]

    if msg == MSG_BLOCK_ADOPTED:
        slot = _optional_int(fields.get("slot")) or 0
        newtip = f"{header_hash}@{slot}"
        switched = fork_hashes is not None and header_hash in fork_hashes
        model = SwitchedToAForkEvent if switched else AddedToCurrentChainEvent
        kind = "SwitchedToAFork" if switched else "AddedToCurrentChain"
        return [
            model.model_validate(
                {
                    "at": at_raw,
                    "ns": f"amaru::blockperf.{msg}",
                    "host": host,
                    "data": {"newtip": newtip, "kind": kind},
                }
            )
        ]

    return []


# ---------------------------------------------------------------------------
# Peer action parsing
# ---------------------------------------------------------------------------


def parse_amaru_peer_action(message: dict[str, Any]) -> AmaruPeerAction | None:
    """Parse one Amaru log dict into a peer action, or None if not peer-relevant."""
    if not is_amaru_message(message):
        return None
    fields: dict[str, Any] = message["fields"]
    msg = fields.get("message")
    if msg not in _PEER_MESSAGES:
        return None

    target = str(message.get("target") or "")

    # Prefer amaru::node run for generation; ignore other "run" spans.
    if msg == MSG_NODE_RUN and "amaru::node" not in target:
        return None
    # shutdown: accept lifecycle target or bare message
    if msg == MSG_SHUTDOWN and target and "lifecycle" not in target and "amaru::setup" not in target:
        # Still allow if target empty / unknown; only skip obvious mismatches.
        if not target.startswith("amaru::"):
            pass

    at = _parse_at(message, str(msg))

    remote_addr = remote_port = None
    peer = fields.get("peer")
    if isinstance(peer, str) and peer:
        try:
            remote_addr, remote_port = parse_peer_hostport(peer)
        except ValueError as e:
            logger.warning("Amaru peer parse failed", message=msg, peer=peer, error=str(e))
            return None

    conn_id = _optional_int(fields.get("conn_id"))

    if msg in _CONNECT_INITIAL_MSGS or msg == MSG_NODE_RUN:
        return AmaruPeerAction(kind=AmaruActionKind.NODE_START, at=at, ns=str(msg))

    if msg == MSG_SHUTDOWN:
        return AmaruPeerAction(kind=AmaruActionKind.NODE_STOP, at=at, ns=str(msg))

    if msg in _LISTEN_MSGS:
        listen_addr = listen_port = None
        raw = fields.get("listen_addr")
        if isinstance(raw, str) and raw:
            try:
                listen_addr, listen_port = parse_peer_hostport(raw)
            except ValueError as e:
                logger.warning("Amaru listen_addr parse failed", listen_addr=raw, error=str(e))
        return AmaruPeerAction(
            kind=AmaruActionKind.LISTEN,
            at=at,
            ns=str(msg),
            listen_addr=listen_addr,
            listen_port=listen_port,
        )

    if msg in _CONNECT_MSGS:
        if remote_addr is None:
            return None
        return AmaruPeerAction(
            kind=AmaruActionKind.DIAL_HINT,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            we_dialed_hint=True,
        )

    if msg in _HANDSHAKE_MSGS:
        if remote_addr is None:
            return None
        role = fields.get("role")
        return AmaruPeerAction(
            kind=AmaruActionKind.OPEN,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            role=str(role) if role is not None else None,
            we_dialed_hint=str(role).lower() == "initiator" if role is not None else False,
            n2n_version=_optional_int(fields.get("n2n_version")),
            diffusion_mode=_map_diffusion_mode(fields.get("initiator_only_diffusion_mode")),
            peer_sharing=_map_peer_sharing(fields.get("peer_sharing")),
        )

    if msg in _LOCAL_USE_APPLIED_MSGS | _SET_LOCAL_USE_MSGS:
        if remote_addr is None:
            return None
        return AmaruPeerAction(
            kind=AmaruActionKind.TEMPERATURE,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            local_use=_normalize_local_use(fields.get("local_use")),
        )

    if msg in _DEMOTED_MSGS:
        if remote_addr is None:
            return None
        return AmaruPeerAction(
            kind=AmaruActionKind.TEMPERATURE,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            local_use="maintenance",
            demoted=True,
        )

    if msg in _DIED_HANDLED_MSGS:
        if remote_addr is None:
            return None
        role = fields.get("role")
        outcome = fields.get("outcome")
        return AmaruPeerAction(
            kind=AmaruActionKind.CLOSE,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            role=str(role) if role is not None else None,
            we_dialed_hint=str(role).lower() == "initiator" if role is not None else False,
            close_outcome=str(outcome) if outcome is not None else None,
        )

    if msg in _CHILD_DIED_MSGS:
        if remote_addr is None:
            return None
        child = fields.get("child")
        return AmaruPeerAction(
            kind=AmaruActionKind.CLOSE,
            at=at,
            ns=str(msg),
            remote_addr=remote_addr,
            remote_port=remote_port,
            conn_id=conn_id,
            child=str(child) if child is not None else None,
        )

    return AmaruPeerAction(kind=AmaruActionKind.IGNORE, at=at, ns=str(msg))


@dataclass
class AmaruPeerBridge:
    """Stateful Amaru → PeerTracker adapter (listen addr, dial hints, demotes)."""

    tracker: PeerTracker
    default_local_addr: str = "0.0.0.0"
    default_local_port: int = 3001
    listen_addr: str | None = None
    listen_port: int | None = None
    # header_hash values seen with tip.adopt adopt_kind=fork_switch
    fork_hashes: set[str] = field(default_factory=set)
    _dialed: set[str] = field(default_factory=set)
    _demoted: set[str] = field(default_factory=set)
    _seen_conn: set[int] = field(default_factory=set)
    # Prefer died_handled over child_died for the same peer key shortly after.
    _closed_keys: set[str] = field(default_factory=set)

    def _local(self) -> tuple[str, int]:
        addr = self.listen_addr if self.listen_addr is not None else self.default_local_addr
        port = self.listen_port if self.listen_port is not None else self.default_local_port
        return addr, port

    @staticmethod
    def _peer_key(remote_addr: str, remote_port: int) -> str:
        return f"{remote_addr}:{remote_port}"

    def apply_message(self, message: dict[str, Any]) -> list[PeerReport]:
        """Parse and apply one Amaru peer log line. Empty list if ignored."""
        try:
            action = parse_amaru_peer_action(message)
        except ValueError as e:
            logger.warning("Amaru peer action parse error", error=str(e))
            return []
        if action is None or action.kind == AmaruActionKind.IGNORE:
            return []
        return self.apply_action(action)

    def parse_block_events(self, message: dict[str, Any]) -> list[BlockSampleEvent] | None:
        """Parse blockperf / tip.adopt into BlockSampleEvent list (None if unrelated)."""
        local_addr, local_port = self._local()
        try:
            return parse_amaru_block_events(
                message,
                local_addr=local_addr,
                local_port=local_port,
                fork_hashes=self.fork_hashes,
            )
        except ValueError as e:
            logger.warning("Amaru block parse error", error=str(e))
            return []

    def apply_action(self, action: AmaruPeerAction) -> list[PeerReport]:
        if action.kind == AmaruActionKind.NODE_START:
            return self.tracker.on_network_start(action.at, ns=action.ns)

        if action.kind == AmaruActionKind.NODE_STOP:
            return self.tracker.on_network_stop(action.at, ns=action.ns)

        if action.kind == AmaruActionKind.LISTEN:
            if action.listen_addr is not None and action.listen_port is not None:
                self.listen_addr = action.listen_addr
                self.listen_port = action.listen_port
            # Same start burst as connect_initial; PeerTracker debounces.
            return self.tracker.on_network_start(action.at, ns=action.ns)

        if action.kind == AmaruActionKind.DIAL_HINT:
            assert action.remote_addr is not None and action.remote_port is not None
            self._dialed.add(self._peer_key(action.remote_addr, action.remote_port))
            if action.conn_id is not None:
                self._seen_conn.add(action.conn_id)
            return []

        if action.kind == AmaruActionKind.OPEN:
            return self._open(action)

        if action.kind == AmaruActionKind.TEMPERATURE:
            return self._temperature(action)

        if action.kind == AmaruActionKind.CLOSE:
            return self._close(action)

        return []

    def _open(self, action: AmaruPeerAction) -> list[PeerReport]:
        assert action.remote_addr is not None and action.remote_port is not None
        local_addr, local_port = self._local()
        key = self._peer_key(action.remote_addr, action.remote_port)
        we_dialed = key in self._dialed or action.we_dialed_hint
        if action.conn_id is not None:
            self._seen_conn.add(action.conn_id)
        self._closed_keys.discard(key)
        reports = self.tracker.open_handshake(
            local_addr=local_addr,
            local_port=local_port,
            remote_addr=action.remote_addr,
            remote_port=action.remote_port,
            n2n_version=action.n2n_version,
            diffusion_mode=action.diffusion_mode,
            peer_sharing=action.peer_sharing,
            peras_support=None,
            at=action.at,
            ns=action.ns,
        )
        if we_dialed:
            session = self.tracker._find_open(
                local_addr, local_port, action.remote_addr, action.remote_port
            )
            if session is not None:
                session.we_dialed = True
        return reports

    def _temperature(self, action: AmaruPeerAction) -> list[PeerReport]:
        assert action.remote_addr is not None and action.remote_port is not None
        # Prefer local_use_applied; ignore set_local_use (intent) to avoid doubles.
        if action.ns in _SET_LOCAL_USE_MSGS:
            return []

        local_addr, local_port = self._local()
        key = self._peer_key(action.remote_addr, action.remote_port)
        we_dialed = True if key in self._dialed else None

        if action.demoted or action.local_use == "maintenance":
            self._demoted.add(key)
            return self.tracker.set_outbound_temperature(
                local_addr=local_addr,
                local_port=local_port,
                remote_addr=action.remote_addr,
                remote_port=action.remote_port,
                state=PeerState.WARM,
                at=action.at,
                ns=action.ns,
                we_dialed=we_dialed,
            )

        if action.local_use == "diffusion":
            return self.tracker.set_outbound_temperature(
                local_addr=local_addr,
                local_port=local_port,
                remote_addr=action.remote_addr,
                remote_port=action.remote_port,
                state=PeerState.HOT,
                at=action.at,
                ns=action.ns,
                we_dialed=we_dialed,
            )

        if action.local_use == "none":
            # Idle after HS: no temperature submit. If we were Hot, demote to Warm.
            session = self.tracker._find_open(
                local_addr, local_port, action.remote_addr, action.remote_port
            )
            if session is not None and session.outbound_temperature == PeerState.HOT:
                return self.tracker.set_outbound_temperature(
                    local_addr=local_addr,
                    local_port=local_port,
                    remote_addr=action.remote_addr,
                    remote_port=action.remote_port,
                    state=PeerState.WARM,
                    at=action.at,
                    ns=action.ns,
                    we_dialed=we_dialed,
                )
            if session is not None:
                self.tracker.touch_signal(action.remote_addr, action.at)
            return []

        return []

    def _close(self, action: AmaruPeerAction) -> list[PeerReport]:
        assert action.remote_addr is not None and action.remote_port is not None
        local_addr, local_port = self._local()
        key = self._peer_key(action.remote_addr, action.remote_port)

        # Handshake child died without a prior open → failed attempt, skip.
        if action.ns in _CHILD_DIED_MSGS and action.child == "Handshake":
            session = self.tracker._find_open(
                local_addr, local_port, action.remote_addr, action.remote_port
            )
            if session is None:
                return []

        # kept_for_* means the other direction may still be live; do not full-close.
        if action.close_outcome and action.close_outcome.startswith("kept_for_"):
            return []

        # child_died often precedes died_handled; skip duplicate close.
        if key in self._closed_keys:
            return []

        session = self.tracker._find_open(
            local_addr, local_port, action.remote_addr, action.remote_port
        )
        if session is None:
            return []

        we_dialed = None
        if action.we_dialed_hint or key in self._dialed:
            we_dialed = True
        elif action.role and action.role.lower() == "responder":
            we_dialed = False

        if key in self._demoted:
            reason = CloseReason.DEMOTED_COLD
        else:
            reason = CloseReason.IG_MUX_ERROR

        reports = self.tracker.close_connection(
            local_addr=local_addr,
            local_port=local_port,
            remote_addr=action.remote_addr,
            remote_port=action.remote_port,
            at=action.at,
            ns=action.ns,
            reason=reason,
            we_dialed=we_dialed,
        )
        if reports:
            self._closed_keys.add(key)
            self._demoted.discard(key)
            self._dialed.discard(key)
        return reports
