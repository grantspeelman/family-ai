import 'package:flutter/material.dart';

import 'account_form.dart';
import 'family_app_client.dart';
import 'registry_client.dart';
import 'waiting_view.dart';

/// Creating an account: the form, then the waiting state for its account.
///
/// The text controllers live here, so going back to the form after a failure
/// keeps what the person typed.
class AccountFlow extends StatefulWidget {
  const AccountFlow({
    super.key,
    required this.client,
    required this.connectFamilyApp,
    required this.pollInterval,
    required this.pollTimeout,
  });

  final RegistryClient client;
  final FamilyAppClient Function(String address) connectFamilyApp;
  final Duration pollInterval;
  final Duration pollTimeout;

  @override
  State<AccountFlow> createState() => _AccountFlowState();
}

class _AccountFlowState extends State<AccountFlow> {
  final _email = TextEditingController();
  final _familyName = TextEditingController();
  String? _accountId;

  @override
  void dispose() {
    _email.dispose();
    _familyName.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final accountId = _accountId;
    return Scaffold(
      body: Center(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(24),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 420),
            child: accountId == null
                ? AccountForm(
                    client: widget.client,
                    email: _email,
                    familyName: _familyName,
                    onCreated: (id) => setState(() => _accountId = id),
                  )
                : WaitingView(
                    key: ValueKey(accountId),
                    client: widget.client,
                    accountId: accountId,
                    connectFamilyApp: widget.connectFamilyApp,
                    pollInterval: widget.pollInterval,
                    pollTimeout: widget.pollTimeout,
                    onStartOver: () => setState(() => _accountId = null),
                  ),
          ),
        ),
      ),
    );
  }
}
