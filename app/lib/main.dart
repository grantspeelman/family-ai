import 'package:flutter/material.dart';

import 'account_flow.dart';
import 'registry_client.dart';

void main() {
  runApp(FamilyAiApp(client: HttpRegistryClient(Uri.parse(registryUrl))));
}

class FamilyAiApp extends StatelessWidget {
  const FamilyAiApp({
    super.key,
    required this.client,
    this.pollInterval = const Duration(seconds: 2),
    this.pollTimeout = const Duration(seconds: 90),
  });

  /// The registry the app creates accounts with.
  final RegistryClient client;

  /// How often the waiting state asks for the account's status.
  final Duration pollInterval;

  /// How long the waiting state polls before it gives up. Longer than the
  /// registry's own 60-second provisioning limit.
  final Duration pollTimeout;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'family-ai',
      home: AccountFlow(
        client: client,
        pollInterval: pollInterval,
        pollTimeout: pollTimeout,
      ),
    );
  }
}
