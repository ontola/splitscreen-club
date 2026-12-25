import 'package:flutter/material.dart';

import '../app_state.dart';
import '../theme.dart';
import '../layout.dart';
import '../widgets/email_sign_in.dart';

/// Sign in with a GameNight account: GameNight emails a 6-digit code.
/// Pops with true once signed in.
class SignInScreen extends StatefulWidget {
  final AppState state;

  /// Why the player is asked, e.g. to join a room with its code.
  final String? reason;
  const SignInScreen({super.key, required this.state, this.reason});

  @override
  State<SignInScreen> createState() => _SignInScreenState();
}

class _SignInScreenState extends State<SignInScreen> {
  bool _completed = false;

  @override
  void initState() {
    super.initState();
    widget.state.addListener(_signedInElsewhere);
  }

  /// The link in the email can finish the sign-in while this screen is open.
  void _signedInElsewhere() {
    if (widget.state.signedIn && !widget.state.signingIn) _finish();
  }

  void _finish() {
    if (!mounted || _completed) return;
    final route = ModalRoute.of(context);
    // Popped routes stay mounted during their exit animation. Further account
    // updates must never pop the home screen underneath this screen.
    if (route == null || !route.isActive || route.isFirst) return;
    _completed = true;
    if (route.isCurrent) {
      Navigator.of(context).pop(true);
    } else {
      Navigator.of(context).removeRoute(route, true);
    }
  }

  @override
  void dispose() {
    widget.state.removeListener(_signedInElsewhere);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Sign in')),
      body: ContentWidth(
        child: ListView(
          padding: const EdgeInsets.all(16),
          children: [
            Section(
              title: 'Your Splitscreen Club account',
              children: [
                Hint(
                  widget.reason ?? 'Played before? Your saved player comes back. New here? This creates your account.',
                ),
                const SizedBox(height: 16),
                EmailSignIn(
                  state: widget.state,
                  autofocus: true,
                  onSignedIn: _finish,
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
