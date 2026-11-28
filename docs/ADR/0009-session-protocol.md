# ADR 0009: Session protocol framing

- Status: Accepted
- Date: 2026-11-28

## Context
We need a versioned, transport-independent protocol with low overhead on the video path.

## Decision
A fixed 24-byte little-endian header (magic, version, channel, flags, seq, capture timestamp, length; 8 MiB cap) on every message. Control payloads are Protocol Buffers (prost / protobuf-kotlin-lite). Video payloads are raw H.264 Annex-B access units. See `docs/PROTOCOL.md`.

## Consequences
A single TCP stream multiplexes channels in M1. Head-of-line blocking is accepted on wired links; Wi-Fi (M7) may split video onto UDP.

## Validation
Unit tests and golden vectors shared by the Rust and Kotlin parsers.
