import { checkHealth } from "./api";
import { registerContextMenu } from "./contextMenu";
import { UncensorPlayer } from "./player";

function waitForSpicetify(): Promise<void> {
  return new Promise((resolve) => {
    const check = () => {
      if (
        typeof Spicetify !== "undefined" &&
        Spicetify.Player &&
        Spicetify.ContextMenu?.Item &&
        typeof Spicetify.URI?.fromString === "function" &&
        Spicetify.URI?.Type?.TRACK &&
        Spicetify.CosmosAsync
      ) {
        resolve();
        return;
      }
      setTimeout(check, 200);
    };
    check();
  });
}

async function main(): Promise<void> {
  await waitForSpicetify();

  const health = await checkHealth();
  if (!health) {
    Spicetify.showNotification(
      "Spicetify Uncensor: локальный бэкенд недоступен (127.0.0.1:18492)",
      true
    );
  }

  const player = new UncensorPlayer();
  player.init();
  registerContextMenu(player);
}

void main();
