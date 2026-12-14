import 'package:family_ai_app/main.dart';
import 'package:family_ai_app/registry_client.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fake_family_app.dart';
import 'fake_registry_client.dart';

const email = Key('email');
const familyName = Key('familyName');
const submit = Key('submit');

Future<FakeRegistryClient> pumpApp(WidgetTester tester) async {
  final client = FakeRegistryClient();
  await tester.pumpWidget(
    FamilyAiApp(
      client: client,
      familyAppHttp: FakeFamilyApp().client,
      pollInterval: const Duration(seconds: 1),
      pollTimeout: const Duration(seconds: 10),
    ),
  );
  return client;
}

Future<void> fillIn(
  WidgetTester tester, {
  String emailText = 'ana@example.com',
  String familyText = 'Silva',
}) async {
  await tester.enterText(find.byKey(email), emailText);
  await tester.enterText(find.byKey(familyName), familyText);
}

Future<void> tapSubmit(WidgetTester tester) async {
  await tester.tap(find.byKey(submit));
  await tester.pump();
}

String fieldText(WidgetTester tester, Key key) =>
    tester.widget<TextField>(find.byKey(key)).controller!.text;

bool submitEnabled(WidgetTester tester) =>
    tester.widget<FilledButton>(find.byKey(submit)).onPressed != null;

void main() {
  testWidgets('starts on the account form', (tester) async {
    await pumpApp(tester);

    expect(find.text("Create your family's account"), findsOneWidget);
    expect(find.byKey(email), findsOneWidget);
    expect(find.byKey(familyName), findsOneWidget);
    expect(submitEnabled(tester), isTrue);
  });

  testWidgets('empty fields show field errors and send nothing', (
    tester,
  ) async {
    final client = await pumpApp(tester);

    await tapSubmit(tester);

    expect(find.text('Enter your email.'), findsOneWidget);
    expect(find.text('Enter your family name.'), findsOneWidget);
    expect(client.createCalls, isEmpty);
  });

  testWidgets('blank-only fields count as empty', (tester) async {
    final client = await pumpApp(tester);

    await fillIn(tester, emailText: '   ', familyText: '  ');
    await tapSubmit(tester);

    expect(find.text('Enter your email.'), findsOneWidget);
    expect(find.text('Enter your family name.'), findsOneWidget);
    expect(client.createCalls, isEmpty);
  });

  testWidgets('a malformed email shows a field error and sends nothing', (
    tester,
  ) async {
    final client = await pumpApp(tester);

    for (final bad in [
      'ana',
      'ana@',
      '@example.com',
      'ana@example',
      'ana@.com',
      'ana@example.',
      'a b@example.com',
      'a@b@example.com',
    ]) {
      await fillIn(tester, emailText: bad);
      await tapSubmit(tester);

      expect(
        find.text('Enter an email like name@example.com.'),
        findsOneWidget,
        reason: bad,
      );
      expect(find.text('Enter your family name.'), findsNothing);
    }
    expect(client.createCalls, isEmpty);
  });

  testWidgets('a family name over 200 characters shows a field error', (
    tester,
  ) async {
    final client = await pumpApp(tester);

    await fillIn(tester, familyText: 'x' * 201);
    await tapSubmit(tester);

    expect(find.text('Use at most 200 characters.'), findsOneWidget);
    expect(client.createCalls, isEmpty);
  });

  testWidgets('a valid submit calls createAccount once and waits', (
    tester,
  ) async {
    final client = await pumpApp(tester);
    final pending = client.createWaits();

    await fillIn(
      tester,
      emailText: '  ana@example.com ',
      familyText: ' Silva ',
    );
    await tapSubmit(tester);

    expect(client.createCalls, [
      (email: 'ana@example.com', familyName: 'Silva'),
    ]);
    expect(submitEnabled(tester), isFalse);

    await tester.tap(find.byKey(submit), warnIfMissed: false);
    await tester.pump();
    expect(client.createCalls, hasLength(1));

    pending.complete('7');
    await tester.pump();

    expect(find.text("Setting up your family's app…"), findsOneWidget);
    expect(find.byKey(submit), findsNothing);
    expect(client.statusCalls, ['7']);
  });

  testWidgets('a duplicate email shows a message and keeps the values', (
    tester,
  ) async {
    final client = await pumpApp(tester);
    client.createThrows(const RegistryException('EMAIL_TAKEN'));

    await fillIn(tester, emailText: 'ANA@Example.com');
    await tapSubmit(tester);
    await tester.pump();

    expect(
      find.text('An account with this email already exists.'),
      findsOneWidget,
    );
    expect(fieldText(tester, email), 'ANA@Example.com');
    expect(fieldText(tester, familyName), 'Silva');
    expect(submitEnabled(tester), isTrue);
  });

  testWidgets('editing the email clears the registry error on it', (
    tester,
  ) async {
    final client = await pumpApp(tester);
    client.createThrows(const RegistryException('EMAIL_TAKEN'));

    await fillIn(tester);
    await tapSubmit(tester);
    await tester.pump();
    await tester.enterText(find.byKey(email), 'bea@example.com');
    await tester.pump();

    expect(
      find.text('An account with this email already exists.'),
      findsNothing,
    );
  });

  testWidgets('each registry error code has a readable message', (
    tester,
  ) async {
    final client = await pumpApp(tester);
    const messages = {
      'INVALID_EMAIL': 'The registry did not accept this email.',
      'INVALID_FAMILY_NAME': 'The registry did not accept this family name.',
      'PROVISIONING_UNAVAILABLE':
          'Accounts cannot be created right now. Try again later.',
      'INTERNAL': 'Something went wrong. Try again later.',
      'SOMETHING_NEW': 'Something went wrong. Try again later.',
    };

    await fillIn(tester);
    for (final MapEntry(key: code, value: message) in messages.entries) {
      client.createThrows(RegistryException(code));
      await tapSubmit(tester);
      await tester.pump();

      expect(find.text(message), findsOneWidget, reason: code);
      expect(fieldText(tester, email), 'ana@example.com');
      expect(fieldText(tester, familyName), 'Silva');
    }
  });

  testWidgets('a network failure shows an error and allows retry', (
    tester,
  ) async {
    final client = await pumpApp(tester);
    client.createThrows(const RegistryNetworkException());
    client.createReturns('8');

    await fillIn(tester);
    await tapSubmit(tester);
    await tester.pump();

    expect(
      find.text(
        'Could not reach the registry. Check your connection and try again.',
      ),
      findsOneWidget,
    );
    expect(fieldText(tester, email), 'ana@example.com');
    expect(fieldText(tester, familyName), 'Silva');
    expect(submitEnabled(tester), isTrue);

    await tapSubmit(tester);
    await tester.pump();

    expect(client.createCalls, hasLength(2));
    expect(find.text("Setting up your family's app…"), findsOneWidget);
  });
}
