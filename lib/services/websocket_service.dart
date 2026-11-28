import 'dart:async';
import 'dart:convert';
import 'dart:math';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:web_socket_channel/web_socket_channel.dart';
import '../models/connection_info.dart';
import '../models/controller_state.dart';
import '../providers/connection_provider.dart';
import 'haptic_service.dart';

/// Service responsible for the low-latency WebSocket link, token authentication handshake,
/// heartbeat ping/pong latency measurement, controller input streaming, and automatic reconnection.
class WebSocketService {
  final Ref _ref;
  WebSocketChannel? _channel;
  StreamSubscription? _subscription;
  Timer? _heartbeatTimer;
  Timer? _reconnectTimer;

  bool _isDisposed = false;
  bool _intentionalDisconnect = false;
  bool _isConnecting = false;
  Completer<bool>? _handshakeCompleter;

  // Cached credentials for seamless auto-reconnect
  String? _lastHost;
  int? _lastPort;
  String? _lastToken;
  String _lastClientName = 'Android Gamepad';

  int _reconnectAttempt = 0;
  static const int maxReconnectAttempts = 5;

  WebSocketService(this._ref) {
    HapticService.instance.init();
  }

  bool get isConnected =>
      _ref.read(connectionProvider).status == ConnectionStatus.connected;

  bool get hasCachedCredentials =>
      _lastHost != null && _lastPort != null && _lastToken != null;

  int get reconnectAttempt => _reconnectAttempt;

  /// Connects to the receiver at [host]:[port], executes token authentication handshake,
  /// and establishes the heartbeat monitor. Returns true if pairing succeeds.
  Future<bool> connect({
    required String host,
    required int port,
    required String token,
    String clientName = 'Android Gamepad',
    bool isAutoReconnect = false,
  }) async {
    if (_isConnecting) {
      debugPrint('[WebSocket] Connect already in progress, skipping duplicate attempt.');
      return false;
    }
    _isConnecting = true;

    // Cache connection parameters for reconnection logic
    _lastHost = host;
    _lastPort = port;
    _lastToken = token;
    _lastClientName = clientName;
    _intentionalDisconnect = false;

    if (!isAutoReconnect) {
      _cancelReconnectTimer();
      _reconnectAttempt = 0;
      await _cleanSocket();
      _ref.read(connectionProvider.notifier).setStatus(ConnectionStatus.connecting);
    } else {
      await _cleanSocket();
    }

    final notifier = _ref.read(connectionProvider.notifier);
    final wsUri = Uri.parse('ws://$host:$port');
    _handshakeCompleter = Completer<bool>();

    try {
      _channel = WebSocketChannel.connect(wsUri);
      await _channel!.ready.timeout(const Duration(seconds: 5));

      // If we are auto-reconnecting, keep reconnecting status till ack
      if (!isAutoReconnect) {
        notifier.setStatus(ConnectionStatus.pairing);
      }

      // Listen for server messages (PairAck, Pong, Error)
      _subscription = _channel!.stream.listen(
        (data) => _handleIncomingMessage(data, host, port, token),
        onError: (err) {
          debugPrint('[WebSocket] Socket Error: $err');
          _onConnectionLost(errorMessage: 'Connection error: $err');
        },
        onDone: () {
          debugPrint('[WebSocket] Stream closed by remote peer.');
          _onConnectionLost();
        },
        cancelOnError: true,
      );

      // Send authenticated Pair handshake packet
      final pairPayload = jsonEncode({
        'type': 'pair',
        'token': token,
        'client_name': clientName,
        'client_version': 1,
      });

      _channel!.sink.add(pairPayload);

      // Wait for server PairAck with an 8-second timeout
      final success = await _handshakeCompleter!.future.timeout(
        const Duration(seconds: 8),
        onTimeout: () {
          if (!isAutoReconnect) {
            notifier.setStatus(
              ConnectionStatus.failed,
              errorMessage: 'Pairing handshake timed out. Check PC receiver.',
            );
            disconnect(reason: 'timeout');
          }
          return false;
        },
      );

      _isConnecting = false;

      if (success) {
        _reconnectAttempt = 0;
      } else if (isAutoReconnect && !_intentionalDisconnect && !_isDisposed) {
        await _cleanSocket();
        _scheduleNextReconnect();
      }

      return success;
    } catch (e) {
      _isConnecting = false;
      debugPrint('[WebSocket] Connection attempt failed: $e');
      await _cleanSocket();
      if (isAutoReconnect) {
        _scheduleNextReconnect();
      } else {
        notifier.setStatus(
          ConnectionStatus.failed,
          errorMessage: 'Could not connect to $host:$port ($e)',
        );
        await disconnect(reason: 'connect_error');
      }
      return false;
    }
  }

  void _handleIncomingMessage(
    dynamic data,
    String host,
    int port,
    String token,
  ) {
    try {
      final json = jsonDecode(data as String) as Map<String, dynamic>;
      final type = json['type'] as String?;

      switch (type) {
        case 'pair_ack':
          final success = json['success'] as bool? ?? false;
          final serverName = json['server_name'] as String? ?? 'Windows PC';
          final message = json['message'] as String? ?? '';
          final playerSlot = json['player_slot'] as int?;
          final gameMode = json['game_mode'] as String?;

          if (success) {
            _reconnectAttempt = 0;
            _cancelReconnectTimer();
            _ref.read(connectionProvider.notifier).setConnected(
                  host: host,
                  port: port,
                  serverName: serverName,
                  pairingToken: token,
                  playerSlot: playerSlot,
                  gameMode: gameMode,
                );
            _startHeartbeat();
            HapticService.instance.testBuzz(durationMs: 80, strength: 0.8);
            if (_handshakeCompleter != null && !_handshakeCompleter!.isCompleted) {
              _handshakeCompleter!.complete(true);
            }
          } else {
            // Server explicitly rejected the pair (e.g., token expired or server busy)
            _cancelReconnectTimer();
            _ref.read(connectionProvider.notifier).setStatus(
                  ConnectionStatus.failed,
                  errorMessage: message.isNotEmpty ? message : 'Pairing token rejected.',
                );
            if (_handshakeCompleter != null && !_handshakeCompleter!.isCompleted) {
              _handshakeCompleter!.complete(false);
            }
            disconnect(reason: 'pair_rejected');
          }
          break;
        case 'rumble':
          final large = json['large'] as int? ?? 0;
          final small = json['small'] as int? ?? 0;
          HapticService.instance.triggerRumble(large, small);
          break;


        case 'pong':
          final clientTs = json['client_ts'] as int? ?? 0;
          final now = DateTime.now().millisecondsSinceEpoch;
          final latency = (now - clientTs).clamp(0, 9999);
          _ref.read(connectionProvider.notifier).updateLatency(latency);
          break;

        case 'error':
          final errMsg = json['message'] as String? ?? 'Server error';
          _ref.read(connectionProvider.notifier).setStatus(
                ConnectionStatus.failed,
                errorMessage: errMsg,
              );
          break;
      }
    } catch (e) {
      debugPrint('[WebSocket] Failed to parse message: $e');
    }
  }

  /// Sends a periodic heartbeat ping to measure round-trip latency.
  void _startHeartbeat() {
    _heartbeatTimer?.cancel();
    _heartbeatTimer = Timer.periodic(const Duration(seconds: 2), (_) {
      sendPing();
    });
    // Send immediate ping upon connection
    sendPing();
  }

  /// Transmits a lightweight ping frame with client epoch timestamp.
  void sendPing() {
    if (_channel != null && isConnected) {
      try {
        final pingMsg = jsonEncode({
          'type': 'ping',
          'ts': DateTime.now().millisecondsSinceEpoch,
        });
        _channel!.sink.add(pingMsg);
      } catch (e) {
        debugPrint('[WebSocket] Error sending ping: $e');
      }
    }
  }

  /// Sends controller input frame (twin sticks and button states) to the receiver.
  void sendInput(ControllerState state) {
    if (_channel != null && isConnected) {
      try {
        final payload = jsonEncode({
          'type': 'input',
          ...state.toJson(),
        });
        _channel!.sink.add(payload);
      } catch (e) {
        debugPrint('[WebSocket] Error sending input: $e');
      }
    }
  }

  /// Triggered whenever the remote socket closes unexpectedly or encounters a transport error.
  void _onConnectionLost({String? errorMessage}) {
    _heartbeatTimer?.cancel();
    if (_handshakeCompleter != null && !_handshakeCompleter!.isCompleted) {
      _handshakeCompleter!.complete(false);
    }

    if (_isDisposed || _intentionalDisconnect) {
      return;
    }

    final currentStatus = _ref.read(connectionProvider).status;
    if (currentStatus == ConnectionStatus.connected ||
        currentStatus == ConnectionStatus.reconnecting) {
      // Begin or continue automatic stepped reconnection
      _scheduleNextReconnect();
    } else if (currentStatus == ConnectionStatus.pairing ||
               currentStatus == ConnectionStatus.connecting) {
      _ref.read(connectionProvider.notifier).setStatus(
            ConnectionStatus.failed,
            errorMessage: errorMessage ?? 'Connection closed by remote receiver.',
          );
    }
  }

  void _scheduleNextReconnect() {
    if (_isDisposed || _intentionalDisconnect) return;

    if (_lastHost == null || _lastPort == null || _lastToken == null) {
      _ref.read(connectionProvider.notifier).setStatus(
            ConnectionStatus.failed,
            errorMessage: 'Cannot reconnect: missing connection parameters.',
          );
      return;
    }

    if (_reconnectAttempt >= maxReconnectAttempts) {
      debugPrint('[WebSocket] Reconnect attempts ($maxReconnectAttempts) exhausted.');
      _ref.read(connectionProvider.notifier).setStatus(
            ConnectionStatus.failed,
            errorMessage: 'Connection lost to PC. Reconnection attempts ($maxReconnectAttempts) timed out.',
          );
      return;
    }

    _reconnectAttempt++;
    _ref.read(connectionProvider.notifier).setReconnecting(_reconnectAttempt, maxReconnectAttempts);

    // Stepped backoff delay: 1s, 2s, 3s, 4s, 5s
    final delaySeconds = _reconnectAttempt.clamp(1, 5);
    debugPrint('[WebSocket] Scheduling reconnect attempt #$_reconnectAttempt in ${delaySeconds}s...');

    _cancelReconnectTimer();
    _reconnectTimer = Timer(Duration(seconds: delaySeconds), () async {
      if (_isDisposed || _intentionalDisconnect) return;
      debugPrint('[WebSocket] Executing reconnect attempt #$_reconnectAttempt to $_lastHost:$_lastPort...');
      await connect(
        host: _lastHost!,
        port: _lastPort!,
        token: _lastToken!,
        clientName: _lastClientName,
        isAutoReconnect: true,
      );
    });
  }

  /// Called when the app returns to the foreground so a stalled or dead socket recovers immediately.
  Future<void> onAppResumed() async {
    if (_isDisposed || _intentionalDisconnect || !hasCachedCredentials) {
      return;
    }

    final status = _ref.read(connectionProvider).status;
    if (status == ConnectionStatus.connected) {
      // Probe the existing socket; if it died in the background, sendPing/stream will trigger reconnect
      sendPing();
      return;
    }

    if (status == ConnectionStatus.reconnecting || status == ConnectionStatus.failed) {
      _reconnectAttempt = 0;
      _cancelReconnectTimer();
      await connect(
        host: _lastHost!,
        port: _lastPort!,
        token: _lastToken!,
        clientName: _lastClientName,
        isAutoReconnect: true,
      );
    }
  }

  /// Manually triggers a retry reconnect (e.g. from a UI dialog or button).
  Future<bool> retryReconnect() async {
    if (_lastHost == null || _lastPort == null || _lastToken == null) {
      return false;
    }
    _reconnectAttempt = 0;
    _cancelReconnectTimer();
    return connect(
      host: _lastHost!,
      port: _lastPort!,
      token: _lastToken!,
      clientName: _lastClientName,
      isAutoReconnect: false,
    );
  }

  void _cancelReconnectTimer() {
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
  }

  Future<void> _cleanSocket() async {
    _heartbeatTimer?.cancel();
    _heartbeatTimer = null;

    if (_channel != null) {
      final sub = _subscription;
      _subscription = null;
      final ch = _channel;
      _channel = null;

      try {
        await sub?.cancel().timeout(const Duration(milliseconds: 500), onTimeout: () {});
      } catch (_) {}
      try {
        await ch?.sink.close().timeout(const Duration(milliseconds: 500), onTimeout: () {});
      } catch (_) {}
    }
  }

  /// Gracefully terminates the WebSocket session intentionally.
  Future<void> disconnect({String reason = 'user_exit'}) async {
    _intentionalDisconnect = true;
    _cancelReconnectTimer();
    _reconnectAttempt = 0;

    _heartbeatTimer?.cancel();
    _heartbeatTimer = null;
    HapticService.instance.cancel();

    if (_channel != null) {
      try {
        final discMsg = jsonEncode({
          'type': 'disconnect',
          'reason': reason,
        });
        _channel!.sink.add(discMsg);
      } catch (_) {}

      await _subscription?.cancel();
      _subscription = null;
      await _channel?.sink.close();
      _channel = null;
    }

    if (!_isDisposed) {
      final current = _ref.read(connectionProvider).status;
      if (current != ConnectionStatus.failed) {
        _ref.read(connectionProvider.notifier).disconnect();
      }
    }
  }

  void dispose() {
    _isDisposed = true;
    _intentionalDisconnect = true;
    _cancelReconnectTimer();
    disconnect(reason: 'service_disposed');
  }
}

/// Riverpod provider for the singleton WebSocket connection service.
final webSocketServiceProvider = Provider<WebSocketService>((ref) {
  final service = WebSocketService(ref);
  ref.onDispose(() => service.dispose());
  return service;
});