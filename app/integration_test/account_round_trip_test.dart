// The end-to-end path in a real browser: the account form, the waiting state
// and the direct handoff to the family app, against the real registry, Fly mock
// and family app. The e2e crate starts those services and runs this file with
// `flutter drive`; see e2e/README.md. It needs them, so `flutter test` and the
// `app` CI job do not run it.

import 'package:family_ai_app/main.dart' as app;
import 'package:family_ai_app/registry_client.dart';
import 'package:family_ai_app/round_trip_view.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

/// The origin the e2e harness serves the app from, which the registry and
/// the family apps allow.
const String expectedWebOrigin = String.fromEnvironment('E2E_WEB_ORIGIN');

/// How long the form may take to reach the waiting state after submitting.
const Duration waitingLimit = Duration(seconds: 30);

/// How long the waiting state may take to reach the note read back from the
/// family app. Above the registry's 60-second provisioning limit plus the
/// app's 15-second limit for each family app call.
const Duration noteLimit = Duration(seconds: 120);

/// The step between checks. Short, because the waiting state can be short.
const Duration step = Duration(milliseconds: 50);

/// Texts that mean the path has failed, so the test stops at once rather than
/// waiting out its limit. The registry text is shown when the browser could
/// not complete `createAccount`, a CORS refusal included; the family app text
/// when a call to the family app failed.
const List<String> failureTexts = [
  'Could not reach the registry. Check your connection and try again.',
  'Accounts cannot be created right now. Try again later.',
  'Something went wrong. Try again later.',
  "Setting up your family's app failed.",
  'This is taking longer than expected.',
  "The registry did not say where your family's app is.",
  "Could not reach your family's app. Check your connection and try again.",
];

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('a person goes from the form through waiting to the family app', (
    tester,
  ) async {
    app.main();
    await pumpUntil(
      tester,
      find.byKey(const Key('email')),
      waitingLimit,
      'the form',
    );

    final email = 'e2e-${DateTime.now().microsecondsSinceEpoch}@example.com';
    await tester.enterText(find.byKey(const Key('email')), email);
    await tester.enterText(find.byKey(const Key('familyName')), 'E2E Family');
    await tester.tap(find.byKey(const Key('submit')));

    // Shown only after createAccount succeeded across origins.
    await pumpUntil(
      tester,
      find.text("Setting up your family's app…"),
      waitingLimit,
      'the waiting state',
    );

    // Shown only after POST /notes and GET /notes/{id} to the family app
    // succeeded across origins.
    await pumpUntil(
      tester,
      find.byKey(const Key('noteCreatedAt')),
      noteLimit,
      'the note read back from the family app',
    );

    final id = selectableText(tester, const Key('noteId'));
    final body = selectableText(tester, const Key('noteBody'));
    final createdAt = selectableText(tester, const Key('noteCreatedAt'));
    expect(int.tryParse(id), isNotNull, reason: 'note id "$id"');
    expect(body, roundTripNoteBody);
    expect(
      createdAt,
      matches(RegExp(r'^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$')),
      reason: 'note created_at',
    );

    // The page is on the origin the services allow, and both calls really
    // crossed origins: the page's origin is neither the registry's nor the
    // family app's.
    final page = Uri.base.origin;
    final address = familyAppAddress(tester);
    expect(page, expectedWebOrigin, reason: 'the page origin');
    expect(Uri.parse(registryUrl).origin, isNot(page));
    expect(Uri.parse(address).origin, isNot(page));
  });
}

/// Pumps in short steps until [finder] finds something. Fails, naming [what],
/// as soon as a failure text shows, or once [limit] has passed.
Future<void> pumpUntil(
  WidgetTester tester,
  Finder finder,
  Duration limit,
  String what,
) async {
  final watch = Stopwatch()..start();
  while (true) {
    await tester.pump(step);
    if (finder.evaluate().isNotEmpty) {
      return;
    }
    for (final text in failureTexts) {
      if (find.text(text).evaluate().isNotEmpty) {
        fail('waiting for $what, the app showed: $text');
      }
    }
    if (watch.elapsed > limit) {
      fail('$what did not appear within ${limit.inSeconds} seconds');
    }
  }
}

String selectableText(WidgetTester tester, Key key) =>
    tester.widget<SelectableText>(find.byKey(key)).data ?? '';

/// The family app address the ready state shows, as the registry returned it.
String familyAppAddress(WidgetTester tester) {
  final texts = tester
      .widgetList<SelectableText>(find.byType(SelectableText))
      .map((widget) => widget.data ?? '')
      .where((text) => text.startsWith('http'));
  expect(texts, hasLength(1), reason: 'the family app address on screen');
  return texts.single;
}
