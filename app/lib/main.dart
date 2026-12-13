import 'package:flutter/material.dart';
import 'package:http/http.dart' as http;

import 'account_flow.dart';
import 'family_app_client.dart';
import 'registry_client.dart';

void main() {
  runApp(
    FamilyAiApp(
      client: HttpRegistryClient(Uri.parse(registryUrl)),
      familyAppHttp: http.Client(),
    ),
  );
}

class FamilyAiApp extends StatelessWidget {
  const FamilyAiApp({
    super.key,
    required this.client,
    required this.familyAppHttp,
    this.familyAppTimeout = const Duration(seconds: 15),
    this.pollInterval = const Duration(seconds: 2),
    this.pollTimeout = const Duration(seconds: 90),
  });

  /// The registry the app creates accounts with.
  final RegistryClient client;

  /// The HTTP client for calls straight to the family's app, once it is
  /// ready. These never go through the registry.
  final http.Client familyAppHttp;

  /// How long each call to the family's app may take before it counts as
  /// unreachable.
  final Duration familyAppTimeout;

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
        connectFamilyApp: (address) => FamilyAppClient.forAddress(
          address,
          httpClient: familyAppHttp,
          requestTimeout: familyAppTimeout,
        ),
        pollInterval: pollInterval,
        pollTimeout: pollTimeout,
      ),
    );
  }
}
