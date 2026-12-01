import 'package:flutter/material.dart';

import 'registry_client.dart';

/// The longest email the registry accepts, in Unicode code points.
const int maxEmailLength = 254;

/// The longest family name the registry accepts, in Unicode code points.
const int maxFamilyNameLength = 200;

/// The error for [email], already trimmed, or null if it looks like an email.
/// Mirrors the registry's sanity check: one `@` with something before it, a
/// domain with a `.` that is neither first nor last, and no whitespace.
String? emailError(String email) {
  if (email.isEmpty) {
    return 'Enter your email.';
  }
  final at = email.indexOf('@');
  final domain = at < 0 ? '' : email.substring(at + 1);
  final dotInside =
      domain.length > 2 && domain.substring(1, domain.length - 1).contains('.');
  final looksValid =
      email.runes.length <= maxEmailLength &&
      !email.contains(RegExp(r'\s')) &&
      at > 0 &&
      !domain.contains('@') &&
      dotInside;
  return looksValid ? null : 'Enter an email like name@example.com.';
}

/// The error for [familyName], already trimmed, or null if it is fine.
String? familyNameError(String familyName) {
  if (familyName.isEmpty) {
    return 'Enter your family name.';
  }
  if (familyName.runes.length > maxFamilyNameLength) {
    return 'Use at most $maxFamilyNameLength characters.';
  }
  return null;
}

/// The email and family name form. Calls [onCreated] with the new account's
/// id once the registry has created it.
class AccountForm extends StatefulWidget {
  const AccountForm({
    super.key,
    required this.client,
    required this.email,
    required this.familyName,
    required this.onCreated,
  });

  final RegistryClient client;
  final TextEditingController email;
  final TextEditingController familyName;
  final ValueChanged<String> onCreated;

  @override
  State<AccountForm> createState() => _AccountFormState();
}

class _AccountFormState extends State<AccountForm> {
  String? _emailError;
  String? _familyNameError;
  String? _formError;
  bool _submitting = false;

  Future<void> _submit() async {
    if (_submitting) {
      return;
    }
    final email = widget.email.text.trim();
    final familyName = widget.familyName.text.trim();
    setState(() {
      _emailError = emailError(email);
      _familyNameError = familyNameError(familyName);
      _formError = null;
    });
    if (_emailError != null || _familyNameError != null) {
      return;
    }
    setState(() => _submitting = true);
    try {
      final id = await widget.client.createAccount(
        email: email,
        familyName: familyName,
      );
      if (mounted) {
        widget.onCreated(id);
      }
    } on RegistryException catch (error) {
      if (mounted) {
        setState(() {
          _submitting = false;
          _showRegistryError(error.code);
        });
      }
    } on RegistryNetworkException {
      if (mounted) {
        setState(() {
          _submitting = false;
          _formError =
              'Could not reach the registry. '
              'Check your connection and try again.';
        });
      }
    }
  }

  void _showRegistryError(String code) {
    switch (code) {
      case 'EMAIL_TAKEN':
        _emailError = 'An account with this email already exists.';
      case 'INVALID_EMAIL':
        _emailError = 'The registry did not accept this email.';
      case 'INVALID_FAMILY_NAME':
        _familyNameError = 'The registry did not accept this family name.';
      case 'PROVISIONING_UNAVAILABLE':
        _formError = 'Accounts cannot be created right now. Try again later.';
      default:
        _formError = 'Something went wrong. Try again later.';
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final formError = _formError;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          "Create your family's account",
          style: theme.textTheme.headlineSmall,
        ),
        const SizedBox(height: 24),
        TextField(
          key: const Key('email'),
          controller: widget.email,
          enabled: !_submitting,
          keyboardType: TextInputType.emailAddress,
          autofillHints: const [AutofillHints.email],
          textInputAction: TextInputAction.next,
          decoration: InputDecoration(
            labelText: 'Email',
            errorText: _emailError,
            border: const OutlineInputBorder(),
          ),
          onChanged: (_) {
            if (_emailError != null) {
              setState(() => _emailError = null);
            }
          },
        ),
        const SizedBox(height: 16),
        TextField(
          key: const Key('familyName'),
          controller: widget.familyName,
          enabled: !_submitting,
          textInputAction: TextInputAction.done,
          decoration: InputDecoration(
            labelText: 'Family name',
            errorText: _familyNameError,
            border: const OutlineInputBorder(),
          ),
          onChanged: (_) {
            if (_familyNameError != null) {
              setState(() => _familyNameError = null);
            }
          },
          onSubmitted: (_) => _submit(),
        ),
        if (formError != null) ...[
          const SizedBox(height: 16),
          Text(formError, style: TextStyle(color: theme.colorScheme.error)),
        ],
        const SizedBox(height: 24),
        FilledButton(
          key: const Key('submit'),
          onPressed: _submitting ? null : _submit,
          child: Text(_submitting ? 'Creating account…' : 'Create account'),
        ),
      ],
    );
  }
}
