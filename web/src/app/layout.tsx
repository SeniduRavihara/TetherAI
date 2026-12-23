import type { Metadata, Viewport } from "next";
import { catchInstall } from "@/lib/catchInstall";
import "./globals.css";

export const metadata: Metadata = {
  title: "Tether",
  description: "Send coding tasks from your phone to your own computer.",
  icons: { icon: [{ url: "/favicon.ico", sizes: "16x16 32x32" }, { url: "/icon.svg", type: "image/svg+xml", sizes: "any" }], apple: "/icon-192.png" },
  manifest: "/manifest.json",
  appleWebApp: {
    capable: true,
    statusBarStyle: "default",
    title: "Tether",
  },
};

export const viewport: Viewport = {
  width: "device-width",
  initialScale: 1,
  viewportFit: "cover",
  interactiveWidget: "resizes-content",
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#fbfaf8" },
    { media: "(prefers-color-scheme: dark)", color: "#1b191f" },
  ],
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="en">
      <body className="antialiased min-h-screen">
        <script dangerouslySetInnerHTML={{ __html: catchInstall }} />
        {children}
      </body>
    </html>
  );
}
