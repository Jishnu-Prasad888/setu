# ADR 0002: One core, multiple compositor adapters

- Status: Accepted
- Date: 2026-11-28

## Context
There is no universal Wayland API for creating virtual outputs.

## Decision
A single Rust core (`bridge-*`) plus isolated `compositor-<name>` crates that implement a shared, capability-negotiated contract (`compositor-api`). The core never depends on compositor-specific crates.

## Consequences
Each backend needs its own adapter and test-matrix row, but protocol, transport and the Android app are shared.

## Validation
A second adapter (M5) lands without changes to the core crates.
