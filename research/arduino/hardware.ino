// Chewing detection: piezo film on the temple (temporalis), ESP32-S3-CAM board.
// Pin GPIO1 (ADC1_CH0), mid-rail biased: 3V3-[R]-GPIO1-[R]-GND, piezo GPIO1->GND.
// ADC1 is used so readings stay valid with Wi-Fi active (ADC2 is shared with the radio).
// Serial Plotter or Monitor at 115200.
// If the USB-C port is the S3's native USB: Tools > USB CDC On Boot > Enabled.
// If it goes through a USB-UART bridge (U0TXD/U0RXD = GPIO43/44): leave it Disabled.

#if !defined(CONFIG_IDF_TARGET_ESP32S3)
#error "This sketch targets ESP32-S3 (GPIO1 = ADC1_CH0). Select an ESP32-S3 board."
#endif

// ---- Tuning ---------------------------------------------------------------
const int      PIEZO_PIN        = 1;     // GPIO1 / ADC1_CH0
const uint32_t WINDOW_MS        = 20;    // 50 Hz envelope rate

// Per-pulse detection (lower = more sensitive)
const float    MIN_PULSE_MV     = 6;     // absolute floor for a pulse above noise
const float    PULSE_FACTOR     = 1.25f; // pulse must exceed noise * this
const int      OVERSAMPLE       = 8;     // ADC reads averaged per point (cuts ADC noise)
const float    NOISE_RISE       = 0.0005f; // noise floor upward drift rate
const float    ATTACK           = 0.5f;
const float    RELEASE          = 0.15f;

// Rhythm gating (wider = less strict)
const uint32_t MIN_CHEW_GAP_MS  = 250;   // faster than 4 Hz = same chew / noise
const uint32_t MAX_CHEW_GAP_MS  = 2000;  // slower than 0.5 Hz = not a rhythm
const int      CHEWS_TO_START   = 2;     // pulses in rhythm before "chewing"
const uint32_t STOP_AFTER_MS    = 3000;  // no pulse this long -> stopped

const bool     PLOTTER_MODE     = true;  // false = event log
// ---------------------------------------------------------------------------

float noiseMv = 0, envelopeMv = 0;
bool  pulseHigh = false, chewing = false;
uint32_t lastPulseMs = 0, rhythmCount = 0, totalChews = 0, chewStartMs = 0;

int sampleP2P(uint32_t durationMs) {
  int lo = INT_MAX, hi = INT_MIN;
  uint32_t start = millis();
  while (millis() - start < durationMs) {
    int32_t acc = 0;
    for (int i = 0; i < OVERSAMPLE; i++) acc += analogReadMilliVolts(PIEZO_PIN);
    int mv = acc / OVERSAMPLE;
    if (mv < lo) lo = mv;
    if (mv > hi) hi = mv;
  }
  return hi - lo;
}

void setup() {
  Serial.begin(115200);
  delay(1500);
  analogReadResolution(12);
  analogSetPinAttenuation(PIEZO_PIN, ADC_11db);   // ~0-3.1 V range
  // No pinMode(): on arduino-esp32 v3 it detaches the pin from the ADC.

  // Seed noise estimate (jaw relaxed for ~1 s). Keeps adapting afterwards.
  for (int i = 0; i < 50; i++) noiseMv += sampleP2P(WINDOW_MS);
  noiseMv /= 50;

  if (!PLOTTER_MODE)
    Serial.printf("bias=%d mV  initial noise=%.1f mV\n",
                  analogReadMilliVolts(PIEZO_PIN), noiseMv);
}

void loop() {
  uint32_t now = millis();
  float p2p = sampleP2P(WINDOW_MS);

  // Envelope follower.
  envelopeMv += ((p2p > envelopeMv) ? ATTACK : RELEASE) * (p2p - envelopeMv);

  // Adaptive noise floor: falls quickly, rises very slowly, frozen during pulses.
  if (!pulseHigh) {
    float k = (envelopeMv < noiseMv) ? 0.05f : NOISE_RISE;
    noiseMv += k * (envelopeMv - noiseMv);
  }

  float onThresh  = noiseMv + max(MIN_PULSE_MV, noiseMv * (PULSE_FACTOR - 1.0f));
  float offThresh = noiseMv + 0.5f * (onThresh - noiseMv);

  // Pulse detection with hysteresis + refractory period.
  if (!pulseHigh && envelopeMv > onThresh && now - lastPulseMs >= MIN_CHEW_GAP_MS) {
    pulseHigh = true;
    uint32_t gap = now - lastPulseMs;
    rhythmCount = (gap <= MAX_CHEW_GAP_MS) ? rhythmCount + 1 : 1;
    lastPulseMs = now;

    if (!chewing && rhythmCount >= CHEWS_TO_START) {
      chewing = true;
      chewStartMs = now;
      totalChews += rhythmCount;                 // count the ones that qualified it
      if (!PLOTTER_MODE) Serial.printf("%7lu  CHEWING START\n", now);
    } else if (chewing) {
      totalChews++;
      if (!PLOTTER_MODE) Serial.printf("%7lu  chew  (%.0f/min)  total=%lu\n",
                                       now, 60000.0f / gap, totalChews);
    }
  } else if (pulseHigh && envelopeMv < offThresh) {
    pulseHigh = false;
  }

  // Stop condition.
  if (chewing && now - lastPulseMs > STOP_AFTER_MS) {
    chewing = false;
    rhythmCount = 0;
    if (!PLOTTER_MODE) Serial.printf("%7lu  CHEWING STOP  (%.1f s)\n",
                                     now, (lastPulseMs - chewStartMs) / 1000.0f);
  }

  if (PLOTTER_MODE) {
    Serial.printf("signal:%.0f,threshold:%.0f,noise:%.0f,chewing:%d\n",
                  envelopeMv, onThresh, noiseMv, chewing ? (int)onThresh : 0);
  }
}