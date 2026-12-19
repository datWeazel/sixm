import Download from "../Download";
import Code from "../Code";
import Link from "next/link";
export const metadata = { title: "Hosting a server" };
export default function Hosting() {
  return (
    <>
      <h1>Hosting a server</h1>
      <p>
        Run a session on your own PC or on a separate machine. The host can run
        without a game installation. Keep the console open for the entire
        session.
      </p>
      <Download server />
      <h2>1. Start locally</h2>
      <p>
        Extract the archive into its own folder. Run <code>start.bat</code>,
        choose <strong>Home</strong> and give the server a name. Use the in-game
        browser on the same network to test your first connection.
      </p>
      <h2>2. Choose who can join</h2>
      <p>
        Enter one of these commands in the server console. Changes take effect
        immediately and are saved in <code>server.toml</code>.
      </p>
      <ul>
        <li>
          <code>who home</code> keeps discovery local.
        </li>
        <li>
          <code>who friends</code> removes the server from the public list. Type{" "}
          <code>invite</code> and share the resulting command privately.
        </li>
        <li>
          <code>who everyone</code> publishes your server and its reachable
          address in the public directory.
        </li>
      </ul>
      <blockquote>
        Friends mode is unlisted. Anyone who knows the code or address can still
        join.
      </blockquote>
      <h2>3. Verify the listing</h2>
      <p>
        Run the following command to inspect reachability and the current
        visibility setting.
      </p>
      <Code>who</Code>
      <p>
        For public sessions, look for your name in the{" "}
        <Link href="/servers">server browser</Link>. The directory refreshes
        every minute. Servers check in every 90 seconds. A new server can take
        about five minutes to show everywhere, and so can player counts. A
        server that stops without shutting down cleanly stays listed for up to
        nine minutes after its last check-in; one lost check-in never takes a
        running server off the list.
      </p>
      <h2>Keep your identity</h2>
      <p>
        Press <kbd>Ctrl</kbd> + <kbd>C</kbd> to shut down cleanly. Back up the
        server’s key and certificate privately with your settings. Replacing
        them can change the identity your players trust.
      </p>
      <Link href="/docs/resources">Next up — add a resource →</Link>
    </>
  );
}
