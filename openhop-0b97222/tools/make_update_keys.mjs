// Creates the two Ed25519 keys that sign openhop updates (run once, with Node):
//   node tools\make_update_keys.mjs
//
// The private keys go to %USERPROFILE%\.openhop-keys\ (outside every repo; never commit or upload them):
//   update-primary.pem   used by the website build to sign latest.json on every release
//   update-backup.pem    only if the primary is lost or leaked. Move it OFF this PC (USB stick / password manager).
// The app has both PUBLIC keys built in (src/updater.py UPDATE_KEYS) and only installs updates signed by one.
// Existing keys are never overwritten. Only the public keys are printed.
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const dir = process.env.OPENHOP_KEYS_DIR || path.join(os.homedir(), ".openhop-keys");
fs.mkdirSync(dir, { recursive: true });

for (const name of ["primary", "backup"]) {
  const file = path.join(dir, `update-${name}.pem`);
  let priv;
  if (fs.existsSync(file)) {
    priv = crypto.createPrivateKey(fs.readFileSync(file));
    console.log(`${name}: already exists, kept (${file})`);
  } else {
    const kp = crypto.generateKeyPairSync("ed25519");
    priv = kp.privateKey;
    fs.writeFileSync(file, priv.export({ type: "pkcs8", format: "pem" }), { mode: 0o600, flag: "wx" });
    console.log(`${name}: created ${file}`);
  }
  const spki = crypto.createPublicKey(priv).export({ type: "spki", format: "der" });
  console.log(`  public key (put in UPDATE_KEYS): ${spki.subarray(spki.length - 32).toString("hex")}`);
}
