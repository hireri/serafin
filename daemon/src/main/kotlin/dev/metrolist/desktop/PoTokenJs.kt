// Ported from BitChord (kushagrasinghx/BitChord, GPL-3.0): potoken/PoTokenPage.kt and JavaScriptUtil.kt.
package dev.metrolist.desktop

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import okio.ByteString.Companion.decodeBase64
import okio.ByteString.Companion.toByteString

/**
 * The page a PoToken browser loads: the BgUtils-style BotGuard client whose
 * `runBotGuard`, `createPoTokenMinter` and `obtainPoToken` the minter drives.
 * One copy for the phone's WebView and the desktop's JavaFX WebView alike.
 */
internal const val PO_TOKEN_HTML = """<!DOCTYPE html>
<html lang="en"><head><title></title><script>
    /**
     * BotGuard client for generating poTokens.
     * Updated to fix JavaScript 'this' binding issues and match BgUtils v3.2.0 patterns.
     */

    // Global state for BotGuard
    var bgVmFunctions = null;
    var bgVm = null;
    var bgProgram = null;
    var poTokenMinter = null;  // Minter callback - created ONCE during init, reused for all tokens

    function loadBotGuard(challengeData) {
      bgVm = window[challengeData.globalName];
      bgProgram = challengeData.program;
      bgVmFunctions = null;

      if (!bgVm)
        throw new Error('[BotGuardClient]: VM not found in the global object');

      if (!bgVm.a)
        throw new Error('[BotGuardClient]: Could not load program');

      // Use explicit variable capture instead of 'this' to avoid binding issues
      var vmFunctionsCallback = function (
        asyncSnapshotFunction,
        shutdownFunction,
        passEventFunction,
        checkCameraFunction
      ) {
        bgVmFunctions = {
          asyncSnapshotFunction: asyncSnapshotFunction,
          shutdownFunction: shutdownFunction,
          passEventFunction: passEventFunction,
          checkCameraFunction: checkCameraFunction
        };
      };

      // Execute the BotGuard program
      try {
        bgVm.a(bgProgram, vmFunctionsCallback, true, undefined, function () {/** no-op */ }, [ [], [] ]);
      } catch (e) {
        throw new Error('[BotGuardClient]: Failed to execute program: ' + e.message);
      }

      // Wait for vmFunctions to be populated (async callback)
      return new Promise(function (resolve, reject) {
        var attempts = 0;
        var maxAttempts = 10000; // 10 seconds at 1ms intervals
        var checkInterval = setInterval(function () {
          if (bgVmFunctions && bgVmFunctions.asyncSnapshotFunction) {
            clearInterval(checkInterval);
            resolve({
              vmFunctions: bgVmFunctions,
              vm: bgVm,
              program: bgProgram
            });
          } else if (attempts >= maxAttempts) {
            clearInterval(checkInterval);
            reject(new Error('[BotGuardClient]: Timeout waiting for asyncSnapshotFunction'));
          }
          attempts++;
        }, 1);
      });
    }

    /**
     * Takes a snapshot asynchronously using the loaded BotGuard.
     */
    function snapshot(botguard, args) {
      return new Promise(function (resolve, reject) {
        if (!botguard.vmFunctions || !botguard.vmFunctions.asyncSnapshotFunction) {
          return reject(new Error('[BotGuardClient]: Async snapshot function not found'));
        }

        try {
          botguard.vmFunctions.asyncSnapshotFunction(
            function (response) { resolve(response); },
            [
              args.contentBinding,
              args.signedTimestamp,
              args.webPoSignalOutput,
              args.skipPrivacyBuffer
            ]
          );
        } catch (e) {
          reject(new Error('[BotGuardClient]: Snapshot failed: ' + e.message));
        }
      });
    }

    function runBotGuard(challengeData) {
      var interpreterJavascript = challengeData.interpreterJavascript.privateDoNotAccessOrElseSafeScriptWrappedValue;

      if (interpreterJavascript) {
        new Function(interpreterJavascript)();
      } else {
        throw new Error('[BotGuardClient]: Could not load VM - no interpreter JavaScript');
      }

      var webPoSignalOutput = [];

      return loadBotGuard({
        globalName: challengeData.globalName,
        program: challengeData.program
      }).then(function (botguard) {
        return snapshot(botguard, { webPoSignalOutput: webPoSignalOutput });
      }).then(function (botguardResponse) {
        return { webPoSignalOutput: webPoSignalOutput, botguardResponse: botguardResponse };
      });
    }

    /**
     * Creates the poToken minter callback. MUST be called exactly ONCE during initialization,
     * right after runBotGuard completes. The minter is stored globally and reused for all tokens.
     * NOTE: getMinter() may return a Promise, so this function is async.
     * @param webPoSignalOutput - Array from BotGuard containing the minter factory function
     * @param integrityToken - The integrity token (as bytes/Uint8Array)
     * @returns Promise that resolves when minter is ready
     */
    async function createPoTokenMinter(webPoSignalOutput, integrityToken) {
      console.log('[createPoTokenMinter] ENTER - webPoSignalOutput type: ' + typeof webPoSignalOutput + ', length: ' + (webPoSignalOutput ? webPoSignalOutput.length : 'null'));
      console.log('[createPoTokenMinter] integrityToken type: ' + typeof integrityToken + ', is array: ' + Array.isArray(integrityToken));

      // Get the minter factory function from webPoSignalOutput
      var getMinter = webPoSignalOutput[0];
      console.log('[createPoTokenMinter] getMinter type: ' + typeof getMinter);

      if (!getMinter) {
        throw new Error('PMD:Undefined - webPoSignalOutput[0] is not defined');
      }

      if (typeof getMinter !== 'function') {
        throw new Error('PMD:NotFunction - webPoSignalOutput[0] is not a function, got: ' + typeof getMinter);
      }

      // Create the mint callback by passing the integrity token - THIS MUST ONLY HAPPEN ONCE!
      // NOTE: getMinter() may return a Promise, so we await it
      console.log('[createPoTokenMinter] Calling getMinter(integrityToken)...');
      var mintCallback;
      try {
        var minterResult = getMinter(integrityToken);
        console.log('[createPoTokenMinter] getMinter returned type: ' + typeof minterResult + ', isPromise: ' + (minterResult && typeof minterResult.then === 'function'));
        // Handle both sync and async getMinter
        if (minterResult && typeof minterResult.then === 'function') {
          console.log('[createPoTokenMinter] getMinter returned a Promise, awaiting...');
          mintCallback = await minterResult;
          console.log('[createPoTokenMinter] Promise resolved, mintCallback type: ' + typeof mintCallback);
        } else {
          mintCallback = minterResult;
        }
      } catch (e) {
        console.log('[createPoTokenMinter] getMinter EXCEPTION: ' + e.message);
        throw new Error('GMC:Failed - getMinter() threw: ' + e.message);
      }

      if (!mintCallback) {
        throw new Error('APF:Undefined - mintCallback is undefined');
      }

      if (typeof mintCallback !== 'function') {
        throw new Error('APF:NotFunction - mintCallback is not a function, got: ' + typeof mintCallback);
      }

      // Store the minter globally for reuse
      poTokenMinter = mintCallback;
      console.log('[createPoTokenMinter] SUCCESS - Minter created and stored globally (type: ' + typeof mintCallback + ')');
    }

    /**
     * Mints a poToken using the pre-created minter callback.
     * The minter MUST have been created during initialization via createPoTokenMinter().
     * NOTE: mintCallback() may return a Promise, so this function is async.
     * @param identifier - The identifier to bind the token to (as Uint8Array)
     * @returns Promise<Uint8Array> containing the poToken
     */
    async function obtainPoToken(identifier) {
      if (!poTokenMinter) {
        throw new Error('MNT:NotInit - poTokenMinter was not initialized. Call createPoTokenMinter first.');
      }

      // Mint the token with the identifier
      // NOTE: mintCallback() may return a Promise, so we await it
      var result;
      try {
        var mintResult = poTokenMinter(identifier);
        // Handle both sync and async mintCallback
        if (mintResult && typeof mintResult.then === 'function') {
          console.log('[obtainPoToken] mintCallback returned a Promise, awaiting...');
          result = await mintResult;
        } else {
          result = mintResult;
        }
      } catch (e) {
        throw new Error('MNT:Failed - mintCallback() threw: ' + e.message);
      }

      if (!result) {
        throw new Error('YNJ:Undefined - mint result is undefined');
      }

      if (!(result instanceof Uint8Array)) {
        throw new Error('ODM:Invalid - result is not Uint8Array, got: ' + Object.prototype.toString.call(result));
      }

      // Validate token size (expected 110-128 bytes per BgUtils documentation)
      if (result.length < 100 || result.length > 140) {
        console.warn('[obtainPoToken] Token size ' + result.length + ' bytes may be outside expected range (110-128)');
      }

      return result;
    }
</script></head><body></body></html>
"""

/**
 * Parses the raw challenge data obtained from the Create endpoint and returns an object that can be
 * embedded in a JavaScript snippet.
 */
internal fun parseChallengeData(rawChallengeData: String): String {
    val scrambled = Json.parseToJsonElement(rawChallengeData).jsonArray

    val challengeData = if (scrambled.size > 1 && scrambled[1].jsonPrimitive.isString) {
        val descrambled = descramble(scrambled[1].jsonPrimitive.content)
        Json.parseToJsonElement(descrambled).jsonArray
    } else {
        scrambled[0].jsonArray
    }

    val messageId = challengeData[0].jsonPrimitive.content
    val interpreterHash = challengeData[3].jsonPrimitive.content
    val program = challengeData[4].jsonPrimitive.content
    val globalName = challengeData[5].jsonPrimitive.content
    val clientExperimentsStateBlob = challengeData[7].jsonPrimitive.content

    val privateDoNotAccessOrElseSafeScriptWrappedValue = challengeData[1]
        .takeIf { it !is JsonNull }
        ?.jsonArray
        ?.find { it.jsonPrimitive.isString }
    val privateDoNotAccessOrElseTrustedResourceUrlWrappedValue = challengeData[2]
        .takeIf { it !is JsonNull }
        ?.jsonArray
        ?.find { it.jsonPrimitive.isString }

    return Json.encodeToString(
        JsonObject.serializer(), JsonObject(
            mapOf(
                "messageId" to JsonPrimitive(messageId),
                "interpreterJavascript" to JsonObject(
                    mapOf(
                        "privateDoNotAccessOrElseSafeScriptWrappedValue" to (privateDoNotAccessOrElseSafeScriptWrappedValue
                            ?: JsonNull),
                        "privateDoNotAccessOrElseTrustedResourceUrlWrappedValue" to (privateDoNotAccessOrElseTrustedResourceUrlWrappedValue
                            ?: JsonNull)
                    )
                ),
                "interpreterHash" to JsonPrimitive(interpreterHash),
                "program" to JsonPrimitive(program),
                "globalName" to JsonPrimitive(globalName),
                "clientExperimentsStateBlob" to JsonPrimitive(clientExperimentsStateBlob)
            )
        )
    )
}

/**
 * Parses the raw integrity token data obtained from the GenerateIT endpoint to a JavaScript
 * `Uint8Array` that can be embedded directly in JavaScript code, and a [Long] representing the
 * duration of this token in seconds.
 */
internal fun parseIntegrityTokenData(rawIntegrityTokenData: String): Pair<String, Long> {
    val integrityTokenData = Json.parseToJsonElement(rawIntegrityTokenData).jsonArray
    return base64ToU8(integrityTokenData[0].jsonPrimitive.content) to integrityTokenData[1].jsonPrimitive.long
}

/**
 * Converts a string (usually the identifier used as input to `obtainPoToken`) to a JavaScript
 * `Uint8Array` that can be embedded directly in JavaScript code.
 */
internal fun stringToU8(identifier: String): String {
    return newUint8Array(identifier.toByteArray())
}

/**
 * Takes a poToken encoded as a sequence of bytes represented as integers separated by commas
 * (e.g. "97,98,99" would be "abc"), which is the output of `Uint8Array::toString()` in JavaScript,
 * and converts it to the specific base64 representation for poTokens.
 */
internal fun u8ToBase64(poToken: String): String {
    return poToken.split(",")
        .map { it.toUByte().toByte() }
        .toByteArray()
        .toByteString()
        .base64()
        .replace("+", "-")
        .replace("/", "_")
}

/**
 * Takes the scrambled challenge, decodes it from base64, adds 97 to each byte.
 */
private fun descramble(scrambledChallenge: String): String {
    return base64ToByteString(scrambledChallenge)
        .map { (it + 97).toByte() }
        .toByteArray()
        .decodeToString()
}

/**
 * Decodes a base64 string encoded in the specific base64 representation used by YouTube, and
 * returns a JavaScript `Uint8Array` that can be embedded directly in JavaScript code.
 */
private fun base64ToU8(base64: String): String {
    return newUint8Array(base64ToByteString(base64))
}

private fun newUint8Array(contents: ByteArray): String {
    return "new Uint8Array([" + contents.joinToString(separator = ",") { it.toUByte().toString() } + "])"
}

/**
 * Decodes a base64 string encoded in the specific base64 representation used by YouTube.
 */
private fun base64ToByteString(base64: String): ByteArray {
    val base64Mod = base64
        .replace('-', '+')
        .replace('_', '/')
        .replace('.', '=')

    return (base64Mod.decodeBase64() ?: error("Cannot base64 decode"))
        .toByteArray()
}
