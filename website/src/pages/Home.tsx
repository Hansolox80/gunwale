import { Downloads } from "../sections/Downloads";
import { Faq } from "../sections/Faq";
import { Features } from "../sections/Features";
import { Hero } from "../sections/Hero";
import { News } from "../sections/News";
import { Performance } from "../sections/Performance";
import { Support } from "../sections/Support";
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
      <News />
      <Faq />
      <Support />
    </>
  );
}
