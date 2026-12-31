import { Downloads } from "../sections/Downloads";
import { Features } from "../sections/Features";
import { Hero } from "../sections/Hero";
import { Performance } from "../sections/Performance";
import { Why } from "../sections/Why";
import "../styles/home.css";

export function Home() {
  return (
    <>
      <Hero />
      <Why />
      <Performance />
      <Features />
      <Downloads />
    </>
  );
}
