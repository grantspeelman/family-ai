import 'package:flutter/material.dart';

import 'family_app_client.dart';

/// The note the app writes to show the family app answers.
const String roundTripNoteBody = 'Hello from the family-ai app';

enum _Phase { working, done, failed }

/// Writes a note to the family app at [address] and reads it back, straight
/// from the browser, then shows what was read. On failure it offers a retry.
///
/// A retry after the write succeeded only reads again, so it never stores a
/// second note.
class RoundTripView extends StatefulWidget {
  const RoundTripView({
    super.key,
    required this.address,
    required this.connect,
  });

  /// The family app's address, as the registry returned it.
  final String address;

  /// Makes the client for an address. Throws [FamilyAppException] for an
  /// address it cannot use.
  final FamilyAppClient Function(String address) connect;

  @override
  State<RoundTripView> createState() => _RoundTripViewState();
}

class _RoundTripViewState extends State<RoundTripView> {
  _Phase _phase = _Phase.working;
  int? _writtenId;
  Note? _note;

  /// Bumped for each attempt, so a late answer from an earlier one is ignored.
  int _attempt = 0;

  @override
  void initState() {
    super.initState();
    _run();
  }

  Future<void> _run() async {
    final attempt = ++_attempt;
    try {
      final client = widget.connect(widget.address);
      final id = _writtenId ??= (await client.createNote(roundTripNoteBody)).id;
      final note = await client.readNote(id);
      if (mounted && attempt == _attempt) {
        setState(() {
          _phase = _Phase.done;
          _note = note;
        });
      }
    } on FamilyAppException {
      if (mounted && attempt == _attempt) {
        setState(() => _phase = _Phase.failed);
      }
    }
  }

  void _retry() {
    setState(() => _phase = _Phase.working);
    _run();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final note = _note;
    final children = switch (_phase) {
      _Phase.working => [
        const Center(child: CircularProgressIndicator()),
        const SizedBox(height: 16),
        const Text("Saving a note to your family's app…"),
      ],
      _Phase.done when note != null => [
        Text(
          "Your family's app saved this note and read it back:",
          style: theme.textTheme.titleSmall,
        ),
        const SizedBox(height: 8),
        _field('Note', '${note.id}', const Key('noteId')),
        _field('Text', note.body, const Key('noteBody')),
        _field('Saved at', note.createdAt, const Key('noteCreatedAt')),
      ],
      _ => [
        Text(
          "Could not reach your family's app. "
          'Check your connection and try again.',
          style: TextStyle(color: theme.colorScheme.error),
        ),
        const SizedBox(height: 16),
        FilledButton(
          key: const Key('retryRoundTrip'),
          onPressed: _retry,
          child: const Text('Retry'),
        ),
      ],
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: children,
    );
  }

  Widget _field(String label, String value, Key key) => Padding(
    padding: const EdgeInsets.only(top: 4),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SizedBox(width: 80, child: Text(label)),
        Expanded(child: SelectableText(value, key: key)),
      ],
    ),
  );
}
