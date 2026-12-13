import 'dart:async';

import 'package:flutter/material.dart';

import 'family_app_client.dart';
import 'registry_client.dart';
import 'round_trip_view.dart';

enum _Phase { waiting, ready, failed, timedOut }

/// Polls `accountStatus` for [accountId] every [pollInterval] until the
/// account is ready or failed, or [pollTimeout] passes, and shows the result.
/// Once ready, it hands off to the family app at the address the registry
/// returned, with no further registry calls.
class WaitingView extends StatefulWidget {
  const WaitingView({
    super.key,
    required this.client,
    required this.accountId,
    required this.connectFamilyApp,
    required this.pollInterval,
    required this.pollTimeout,
    required this.onStartOver,
  });

  final RegistryClient client;
  final String accountId;

  /// Makes the client that talks straight to the family app.
  final FamilyAppClient Function(String address) connectFamilyApp;
  final Duration pollInterval;
  final Duration pollTimeout;

  /// Goes back to the form, with what the person typed still in it.
  final VoidCallback onStartOver;

  @override
  State<WaitingView> createState() => _WaitingViewState();
}

class _WaitingViewState extends State<WaitingView> {
  _Phase _phase = _Phase.waiting;
  String? _address;
  Timer? _next;
  Timer? _deadline;

  /// Bumped whenever polling starts or stops, so a late answer from an
  /// earlier round of polling is ignored.
  int _round = 0;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void dispose() {
    _stop();
    super.dispose();
  }

  void _start() {
    _stop();
    _phase = _Phase.waiting;
    _deadline = Timer(widget.pollTimeout, () {
      _stop();
      setState(() => _phase = _Phase.timedOut);
    });
    _poll(_round);
  }

  void _stop() {
    _round++;
    _next?.cancel();
    _deadline?.cancel();
  }

  Future<void> _poll(int round) async {
    AccountProvisioning? result;
    var answered = true;
    try {
      result = await widget.client.accountStatus(widget.accountId);
    } on RegistryException {
      answered = false;
    } on RegistryNetworkException {
      answered = false;
    }
    if (!mounted || round != _round) {
      return;
    }
    // A failed request may be a blip: keep polling until the deadline.
    final status = answered
        ? (result?.status ?? AccountStatus.failed)
        : AccountStatus.provisioning;
    switch (status) {
      case AccountStatus.provisioning:
        _next = Timer(widget.pollInterval, () => _poll(round));
      case AccountStatus.ready:
        _stop();
        setState(() {
          _phase = _Phase.ready;
          _address = result?.address;
        });
      case AccountStatus.failed:
        _stop();
        setState(() => _phase = _Phase.failed);
    }
  }

  @override
  Widget build(BuildContext context) {
    final textTheme = Theme.of(context).textTheme;
    final address = _address;
    final startOver = OutlinedButton(
      onPressed: widget.onStartOver,
      child: const Text('Try again'),
    );
    final children = switch (_phase) {
      _Phase.waiting => [
        const Center(child: CircularProgressIndicator()),
        const SizedBox(height: 24),
        Text("Setting up your family's app…", style: textTheme.titleMedium),
        const SizedBox(height: 8),
        const Text('This usually takes under a minute.'),
      ],
      _Phase.ready => [
        Text("Your family's app is ready.", style: textTheme.titleMedium),
        if (address != null) ...[
          const SizedBox(height: 8),
          SelectableText(address),
          const SizedBox(height: 24),
          RoundTripView(address: address, connect: widget.connectFamilyApp),
        ] else ...[
          const SizedBox(height: 8),
          const Text("The registry did not say where your family's app is."),
          const SizedBox(height: 24),
          startOver,
        ],
      ],
      _Phase.failed => [
        Text(
          "Setting up your family's app failed.",
          style: textTheme.titleMedium,
        ),
        const SizedBox(height: 24),
        startOver,
      ],
      _Phase.timedOut => [
        Text(
          'This is taking longer than expected.',
          style: textTheme.titleMedium,
        ),
        const SizedBox(height: 24),
        FilledButton(
          onPressed: () => setState(_start),
          child: const Text('Keep waiting'),
        ),
        const SizedBox(height: 8),
        startOver,
      ],
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: children,
    );
  }
}
